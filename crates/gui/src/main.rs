//! HP Manager: keyboard lighting and fan control, in stock GTK 4 / libadwaita widgets.

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use hp_manager_common::{
    FanInfo, ManagerProxy, State, CURVE_TEMPS, LIGHT_MODES, MIN_WARM_PCT, NO_FAN_STOP_TEMP,
};
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;
use std::time::{Duration, Instant};

const APP_ID: &str = "com.aadi.hpmanager.gui";
const POLL_SECONDS: u32 = 2;
/// Sliders send their value once they have been still this long.
const DEBOUNCE: Duration = Duration::from_millis(200);
/// Polled state is ignored this long after an edit, so it cannot undo it.
const EDIT_HOLD: Duration = Duration::from_millis(1500);

const FAN_CHOICES: [&str; 4] = ["Automatic", "Maximum", "Fixed speed", "Fan curve"];
const ZONE_NAMES: [&str; 8] = [
    "WASD",
    "Left",
    "Centre",
    "Right",
    "Lightbar 1",
    "Lightbar 2",
    "Lightbar 3",
    "Lightbar 4",
];

/// A slider row that reports changes after [`DEBOUNCE`].
#[derive(Clone)]
struct SliderRow {
    row: adw::ActionRow,
    scale: gtk::Scale,
}

impl SliderRow {
    fn new(title: &str, min: f64, max: f64, step: f64) -> Self {
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, step);
        scale.set_hexpand(true);
        scale.set_width_request(260);
        scale.set_draw_value(true);
        scale.set_value_pos(gtk::PositionType::Right);
        scale.set_digits(0);
        let row = adw::ActionRow::builder().title(title).build();
        row.add_suffix(&scale);
        Self { row, scale }
    }

    fn connect(&self, ui: &Rc<Ui>, apply: impl Fn(&Rc<Ui>) + 'static) {
        let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
        let apply = Rc::new(apply);
        let ui = ui.clone();
        self.scale.connect_value_changed(move |_| {
            if ui.syncing.get() {
                return;
            }
            ui.edited.set(Instant::now());
            if let Some(id) = pending.take() {
                id.remove();
            }
            let (ui, apply, slot) = (ui.clone(), apply.clone(), pending.clone());
            pending.replace(Some(glib::timeout_add_local_once(DEBOUNCE, move || {
                slot.take();
                apply(&ui);
            })));
        });
    }

    fn value(&self) -> f64 {
        self.scale.value().round()
    }
}

struct Ui {
    proxy: ManagerProxy<'static>,
    toasts: adw::ToastOverlay,
    banner: adw::Banner,
    /// Set while widgets are updated from daemon state.
    syncing: Cell<bool>,
    edited: Cell<Instant>,

    power: adw::SwitchRow,
    mode: adw::ComboRow,
    brightness: SliderRow,
    speed: SliderRow,
    reverse: adw::SwitchRow,
    all_zones: gtk::ColorDialogButton,
    zones: Vec<(adw::ActionRow, gtk::ColorDialogButton)>,
    lighting_controls: adw::PreferencesPage,

    fan_page: adw::PreferencesPage,
    temperature: gtk::Label,
    fan_rows: [(adw::ActionRow, gtk::Label); 2],
    fan_mode: adw::ComboRow,
    manual_group: adw::PreferencesGroup,
    manual: SliderRow,
    curve_group: adw::PreferencesGroup,
    curve: Vec<SliderRow>,
}

impl Ui {
    /// Runs a daemon call, reporting failures, then refreshes the widgets.
    fn send<F>(self: &Rc<Self>, call: F)
    where
        F: Future<Output = zbus::Result<String>> + 'static,
    {
        self.edited.set(Instant::now());
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let problem = match call.await {
                Ok(reply) if reply == "OK" => return,
                Ok(_) => "The daemon could not apply that setting".to_owned(),
                Err(e) => format!("Daemon error: {e}"),
            };
            ui.toasts.add_toast(adw::Toast::new(&problem));
            ui.edited.set(Instant::now() - EDIT_HOLD);
            ui.refresh().await;
        });
    }

    async fn refresh(self: &Rc<Self>) {
        let reply = async {
            let state = self.proxy.get_state().await?;
            let fans = self.proxy.get_fan_info().await?;
            zbus::Result::Ok((state, fans))
        }
        .await;
        let parsed = reply.ok().and_then(|(state, fans)| {
            Some((
                serde_json::from_str::<State>(&state).ok()?,
                serde_json::from_str::<FanInfo>(&fans).ok()?,
            ))
        });
        let online = parsed.is_some();
        self.banner.set_revealed(!online);
        self.lighting_controls.set_sensitive(online);
        self.fan_page.set_sensitive(online);
        if let Some((state, fans)) = parsed {
            self.show_readings(&fans);
            if self.edited.get().elapsed() >= EDIT_HOLD {
                self.syncing.set(true);
                self.show_settings(&state, &fans);
                self.syncing.set(false);
            }
        }
    }

    fn show_readings(&self, info: &FanInfo) {
        let temp = info.temp.map_or("—".into(), |t| format!("{t:.0} °C"));
        self.temperature.set_label(&temp);
        for (i, (row, label)) in self.fan_rows.iter().enumerate() {
            let fan = info.fans.get(&(i + 1).to_string());
            row.set_visible(fan.is_some());
            if let Some(fan) = fan {
                label.set_label(&format!("{} RPM", fan.current));
            }
        }
        self.fan_page.set_description(if !info.available {
            "No fan control found. Check that the hp-wmi driver is loaded."
        } else if info.thermal_guard {
            "The CPU is very hot: fans are forced to maximum until it cools."
        } else {
            ""
        });
    }

    fn show_settings(&self, state: &State, info: &FanInfo) {
        self.power.set_active(state.power);
        let mode = LIGHT_MODES.iter().position(|m| *m == state.mode);
        self.mode.set_selected(mode.unwrap_or(0) as u32);
        self.brightness.scale.set_value(state.brightness.into());
        self.speed.scale.set_value(state.speed.into());
        self.speed.row.set_sensitive(state.mode != "static");
        self.reverse.set_active(state.direction == "rtl");
        for (i, ((row, button), color)) in self.zones.iter().zip(&state.colors).enumerate() {
            row.set_visible((i as u32) < info.zones);
            if let Ok(rgba) = gdk::RGBA::parse(format!("#{color}")) {
                button.set_rgba(&rgba);
            }
        }
        // Colour buttons only report changes. When the zones differ, show the
        // shared button as empty so that picking any colour applies it.
        let shown = &state.colors[..(info.zones as usize).min(state.colors.len())];
        let uniform = shown.windows(2).all(|w| w[0] == w[1]);
        let common = shown
            .first()
            .and_then(|c| gdk::RGBA::parse(format!("#{c}")).ok());
        self.all_zones.set_rgba(&match common {
            Some(rgba) if uniform => rgba,
            _ => gdk::RGBA::new(0.0, 0.0, 0.0, 0.0),
        });

        let choice = match state.fan_mode.as_str() {
            "max" => 1,
            "custom" if state.fan_rpm != [0, 0] => 2,
            "custom" => 3,
            _ => 0,
        };
        self.fan_mode.set_selected(choice);
        self.manual_group.set_visible(choice == 2);
        self.curve_group.set_visible(choice == 3);
        let max = info.fans.values().map(|f| f.max).max().unwrap_or(6000);
        self.manual.scale.set_range(1000.0, max.into());
        if state.fan_rpm[0] > 0 {
            self.manual.scale.set_value(state.fan_rpm[0].into());
        }
        for (row, &pct) in self.curve.iter().zip(&state.fan_curve) {
            row.scale.set_value(pct.into());
        }
    }

    fn send_global(self: &Rc<Self>) {
        let proxy = self.proxy.clone();
        let power = self.power.is_active();
        let brightness = self.brightness.value() as i32;
        let direction = if self.reverse.is_active() {
            "rtl"
        } else {
            "ltr"
        };
        self.send(async move { proxy.set_global(power, brightness, direction).await });
    }

    fn send_mode(self: &Rc<Self>) {
        let proxy = self.proxy.clone();
        let mode = LIGHT_MODES[self.mode.selected() as usize % LIGHT_MODES.len()];
        let speed = self.speed.value() as i32;
        self.speed.row.set_sensitive(mode != "static");
        self.send(async move { proxy.set_mode(mode, speed).await });
    }

    fn send_color(self: &Rc<Self>, zone: i32, rgba: gdk::RGBA) {
        let proxy = self.proxy.clone();
        let byte = |v: f32| (v * 255.0).round() as u8;
        let hex = format!(
            "{:02X}{:02X}{:02X}",
            byte(rgba.red()),
            byte(rgba.green()),
            byte(rgba.blue())
        );
        self.send(async move { proxy.set_color(zone, &hex).await });
    }

    fn send_fan_choice(self: &Rc<Self>) {
        let choice = self.fan_mode.selected();
        self.manual_group.set_visible(choice == 2);
        self.curve_group.set_visible(choice == 3);
        match choice {
            2 => self.send_manual(),
            _ => {
                let proxy = self.proxy.clone();
                let mode = match choice {
                    1 => "max",
                    3 => "custom",
                    _ => "auto",
                };
                self.send(async move { proxy.set_fan_mode(mode).await });
            }
        }
    }

    fn send_manual(self: &Rc<Self>) {
        let proxy = self.proxy.clone();
        let rpm = self.manual.value() as i32;
        let second = self.fan_rows[1].0.is_visible();
        self.send(async move {
            let reply = proxy.set_fan_target(1, rpm).await?;
            if reply != "OK" || !second {
                return Ok(reply);
            }
            proxy.set_fan_target(2, rpm).await
        });
    }

    fn send_curve(self: &Rc<Self>) {
        let proxy = self.proxy.clone();
        let curve: Vec<u8> = self.curve.iter().map(|r| r.value() as u8).collect();
        let json = serde_json::to_string(&curve).unwrap_or_default();
        self.send(async move { proxy.set_fan_curve(&json).await });
    }
}

fn color_button() -> gtk::ColorDialogButton {
    let dialog = gtk::ColorDialog::builder().with_alpha(false).build();
    let button = gtk::ColorDialogButton::new(Some(dialog));
    button.set_valign(gtk::Align::Center);
    button
}

fn reading_row(title: &str) -> (adw::ActionRow, gtk::Label) {
    let row = adw::ActionRow::builder().title(title).build();
    let label = gtk::Label::builder()
        .label("—")
        .css_classes(["numeric", "dim-label"])
        .build();
    row.add_suffix(&label);
    (row, label)
}

fn group(title: &str, rows: &[&gtk::Widget]) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(title).build();
    for row in rows {
        group.add(*row);
    }
    group
}

fn build_window(app: &adw::Application, proxy: ManagerProxy<'static>) {
    let power = adw::SwitchRow::builder().title("Keyboard lighting").build();
    let mode_names = [
        "Static",
        "Breathing",
        "Cycle",
        "Wave",
        "Pulse",
        "Chase",
        "Comet",
        "Twinkle",
    ];
    let mode = adw::ComboRow::builder()
        .title("Effect")
        .model(&gtk::StringList::new(&mode_names))
        .build();
    let brightness = SliderRow::new("Brightness", 0.0, 100.0, 1.0);
    let speed = SliderRow::new("Speed", 1.0, 100.0, 1.0);
    let reverse = adw::SwitchRow::builder().title("Reverse direction").build();

    let all_row = adw::ActionRow::builder().title("All zones").build();
    let all_zones = color_button();
    all_row.add_suffix(&all_zones);
    let colors = group("Colours", &[all_row.upcast_ref()]);
    let zones: Vec<_> = ZONE_NAMES
        .iter()
        .map(|name| {
            let row = adw::ActionRow::builder()
                .title(*name)
                .visible(false)
                .build();
            let button = color_button();
            row.add_suffix(&button);
            colors.add(&row);
            (row, button)
        })
        .collect();

    let lighting = adw::PreferencesPage::new();
    lighting.add(&group(
        "Lighting",
        &[
            power.upcast_ref(),
            mode.upcast_ref(),
            brightness.row.upcast_ref(),
            speed.row.upcast_ref(),
            reverse.upcast_ref(),
        ],
    ));
    lighting.add(&colors);

    let (temp_row, temperature) = reading_row("CPU temperature");
    let fan_rows = [reading_row("Fan 1"), reading_row("Fan 2")];
    let fan_mode = adw::ComboRow::builder()
        .title("Fan mode")
        .model(&gtk::StringList::new(&FAN_CHOICES))
        .build();
    let manual = SliderRow::new("Speed (RPM)", 1000.0, 6000.0, 100.0);
    manual.scale.set_value(3000.0);
    let manual_group = group("Fixed speed", &[manual.row.upcast_ref()]);
    let curve_group = adw::PreferencesGroup::builder()
        .title("Fan curve")
        .description("Fan speed in percent at each CPU temperature")
        .build();
    let curve: Vec<SliderRow> = CURVE_TEMPS
        .iter()
        .map(|&temp| {
            let min = if temp < NO_FAN_STOP_TEMP {
                0
            } else {
                MIN_WARM_PCT
            };
            let slider = SliderRow::new(&format!("{temp} °C"), min.into(), 100.0, 5.0);
            curve_group.add(&slider.row);
            slider
        })
        .collect();

    let fan_page = adw::PreferencesPage::new();
    fan_page.add(&group(
        "Status",
        &[
            temp_row.upcast_ref(),
            fan_rows[0].0.upcast_ref(),
            fan_rows[1].0.upcast_ref(),
        ],
    ));
    fan_page.add(&group("Control", &[fan_mode.upcast_ref()]));
    fan_page.add(&manual_group);
    fan_page.add(&curve_group);

    let stack = adw::ViewStack::new();
    stack.add_titled_with_icon(
        &lighting,
        Some("lighting"),
        "Lighting",
        "input-keyboard-symbolic",
    );
    stack.add_titled_with_icon(&fan_page, Some("fans"), "Fans", "weather-windy-symbolic");

    let switcher = adw::ViewSwitcher::builder()
        .stack(&stack)
        .policy(adw::ViewSwitcherPolicy::Wide)
        .build();
    let header = adw::HeaderBar::builder().title_widget(&switcher).build();
    let banner = adw::Banner::new("The hp-manager daemon is not running");
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.add_top_bar(&banner);
    view.set_content(Some(&stack));
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&view));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("HP Manager")
        .default_width(620)
        .default_height(680)
        .content(&toasts)
        .build();

    let ui = Rc::new(Ui {
        proxy,
        toasts,
        banner,
        syncing: Cell::new(false),
        edited: Cell::new(Instant::now() - EDIT_HOLD),
        power,
        mode,
        brightness,
        speed,
        reverse,
        all_zones,
        zones,
        lighting_controls: lighting,
        fan_page,
        temperature,
        fan_rows,
        fan_mode,
        manual_group,
        manual,
        curve_group,
        curve,
    });
    ui.manual_group.set_visible(false);
    ui.curve_group.set_visible(false);
    connect(&ui);

    // Poll only while the window is on screen: every fan reading is a firmware call.
    let poll = {
        let ui = ui.clone();
        let window = window.downgrade();
        move || {
            let Some(window) = window.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !window.is_suspended() {
                let ui = ui.clone();
                glib::spawn_future_local(async move { ui.refresh().await });
            }
            glib::ControlFlow::Continue
        }
    };
    poll();
    glib::timeout_add_seconds_local(POLL_SECONDS, poll);
    window.present();
}

/// Wires widgets to daemon calls. Handlers do nothing while `syncing`.
fn connect(ui: &Rc<Ui>) {
    let user = |ui: &Rc<Ui>, f: fn(&Rc<Ui>)| {
        let ui = ui.clone();
        move || {
            if !ui.syncing.get() {
                f(&ui);
            }
        }
    };
    let f = user(ui, Ui::send_global);
    ui.power.connect_active_notify(move |_| f());
    let f = user(ui, Ui::send_global);
    ui.reverse.connect_active_notify(move |_| f());
    let f = user(ui, Ui::send_mode);
    ui.mode.connect_selected_notify(move |_| f());
    let f = user(ui, Ui::send_fan_choice);
    ui.fan_mode.connect_selected_notify(move |_| f());

    ui.brightness.connect(ui, Ui::send_global);
    ui.speed.connect(ui, Ui::send_mode);
    ui.manual.connect(ui, Ui::send_manual);
    for row in &ui.curve {
        row.connect(ui, Ui::send_curve);
    }

    // Zone 8 means "all zones" to the daemon.
    let buttons = ui.zones.iter().map(|(_, b)| b).enumerate();
    for (zone, button) in buttons.chain([(8, &ui.all_zones)]) {
        let ui = ui.clone();
        button.connect_rgba_notify(move |button| {
            if !ui.syncing.get() {
                ui.send_color(zone as i32, button.rgba());
            }
        });
    }
}

fn main() -> glib::ExitCode {
    // zbus runs its socket I/O on tokio; the UI futures stay on the GLib loop.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("cannot start the async runtime");
    let _guard = runtime.enter();
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(|app| {
        if let Some(window) = app.active_window() {
            window.present();
            return;
        }
        let app = app.clone();
        // Keeps the application alive until the window exists.
        let hold = app.hold();
        glib::spawn_future_local(async move {
            let proxy = async {
                let bus = if std::env::var("HP_MANAGER_BUS").is_ok_and(|v| v == "session") {
                    zbus::Connection::session().await?
                } else {
                    zbus::Connection::system().await?
                };
                ManagerProxy::builder(&bus)
                    // The daemon emits no property signals; do not cache.
                    .cache_properties(zbus::proxy::CacheProperties::No)
                    .build()
                    .await
            };
            match proxy.await {
                Ok(proxy) => build_window(&app, proxy),
                Err(e) => eprintln!("cannot reach the D-Bus system bus: {e}"),
            }
            drop(hold);
        });
    });
    let quit = gio::SimpleAction::new("quit", None);
    let weak = app.downgrade();
    quit.connect_activate(move |_, _| {
        if let Some(app) = weak.upgrade() {
            app.quit();
        }
    });
    app.add_action(&quit);
    app.set_accels_for_action("app.quit", &["<Control>q"]);
    app.run()
}
