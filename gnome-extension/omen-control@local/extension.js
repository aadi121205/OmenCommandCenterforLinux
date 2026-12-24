import GObject from 'gi://GObject';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';
import Clutter from 'gi://Clutter';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import {Slider} from 'resource:///org/gnome/shell/ui/slider.js';
import {QuickMenuToggle, SystemIndicator} from 'resource:///org/gnome/shell/ui/quickSettings.js';

const BUS = 'com.aadi.hpmanager';
const PATH = '/com/aadi/hpmanager';
const POLL_SECONDS = 3;
const HEX_RE = /^[0-9A-Fa-f]{6}$/;

// Fan RPM is never read: on this BIOS every read logs an ACPI error and returns 0.
// The current mode comes from pwm1_enable instead, and which manual profile it is
// from the targets the daemon reports in GetState().
const FAN_PROFILES = [
    {id: 'auto', label: 'Auto', short: 'Auto'},
    {id: 'low', label: 'Manual 2500 RPM', rpm: 2500, short: '2500 RPM'},
    {id: 'medium', label: 'Manual 3500 RPM', rpm: 3500, short: '3500 RPM'},
    {id: 'high', label: 'Manual 4500 RPM', rpm: 4500, short: '4500 RPM'},
    {id: 'max', label: 'Max', short: 'Max'},
    {id: 'custom', label: 'Custom curve', short: 'Custom'},
];

const MODES = [
    ['static', 'Static'], ['breathing', 'Breathing'], ['cycle', 'Cycle'],
    ['wave', 'Wave'], ['pulse', 'Pulse'], ['chase', 'Chase'],
    ['comet', 'Comet'], ['twinkle', 'Twinkle'],
];

const PRESET_COLORS = [
    'FF0000', 'FF8000', 'FFFF00', '00FF00',
    '00FFFF', '0080FF', '8000FF', 'FF00C8', 'FFFFFF',
];

function readText(path) {
    try {
        const [, bytes] = GLib.file_get_contents(path);
        return new TextDecoder().decode(bytes).trim();
    } catch {
        return null;
    }
}

function findHwmon() {
    for (let i = 0; i < 32; i++) {
        const dir = `/sys/class/hwmon/hwmon${i}`;
        if (readText(`${dir}/name`) === 'hp')
            return dir;
    }
    return null;
}

const OmenToggle = GObject.registerClass(
class OmenToggle extends QuickMenuToggle {
    _init() {
        super._init({title: 'OMEN', iconName: 'weather-windy-symbolic'});
        this._manual = null;
        this._busy = false;
        this._state = null;
        this._applying = false;
        this._pollId = null;
        this._debounceId = null;
        this._available = false;
        this._cancellable = new Gio.Cancellable();
        this.menu.setHeader('weather-windy-symbolic', 'OMEN Control');

        this._buildMenu();

        // Clicking the tile flips the fans between Auto and Max.
        this.connect('clicked', () => {
            const id = this._fanCurrent() === 'auto' ? 'max' : 'auto';
            this._applyFan(FAN_PROFILES.find(p => p.id === id));
        });
        this.menu.connect('open-state-changed', (_m, open) => {
            this.sync();
            if (open) {
                this._refreshState();
                this._startPolling();
            } else {
                this._stopPolling();
            }
        });

        this._watchId = Gio.DBus.watch_name(Gio.BusType.SYSTEM, BUS,
            Gio.BusNameWatcherFlags.NONE,
            () => {
                this._setAvailable(true);
                this._refreshState();
            },
            () => this._setAvailable(false));
        this.sync();
    }

    // ---- menu ----

    _buildMenu() {
        this._offline = new PopupMenu.PopupMenuItem('hp-manager daemon not running',
            {reactive: false, can_focus: false});
        this._offline.visible = false;
        this.menu.addMenuItem(this._offline);

        this._body = new PopupMenu.PopupMenuSection();
        this.menu.addMenuItem(this._body);

        // Fans
        this._body.addMenuItem(this._label('Fans'));
        this._fanItems = new Map();
        for (const profile of FAN_PROFILES) {
            const item = new PopupMenu.PopupMenuItem(profile.label);
            item.connect('activate', () => this._applyFan(profile));
            this._body.addMenuItem(item);
            this._fanItems.set(profile.id, item);
        }
        this._body.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        // Keyboard lighting
        this._body.addMenuItem(this._label('Keyboard lighting'));
        this._power = new PopupMenu.PopupSwitchMenuItem('Power', true);
        this._power.connect('toggled', (_i, on) => this._onPower(on));
        this._body.addMenuItem(this._power);

        this._modeSub = new PopupMenu.PopupSubMenuMenuItem('Mode: Static');
        this._modeItems = {};
        for (const [key, label] of MODES) {
            const item = new PopupMenu.PopupMenuItem(label);
            item.connect('activate', () => this._onMode(key));
            this._modeSub.menu.addMenuItem(item);
            this._modeItems[key] = item;
        }
        this._body.addMenuItem(this._modeSub);

        this._colorSub = new PopupMenu.PopupSubMenuMenuItem('Color');
        this._colorSub.menu.addMenuItem(this._colorGrid());
        this._colorSub.menu.addMenuItem(this._colorEntryItem());
        this._body.addMenuItem(this._colorSub);

        this._body.addMenuItem(this._label('Speed'));
        this._speed = this._slider(0.5, () => this._onSpeed());
        this._body.addMenuItem(this._label('Brightness'));
        this._brightness = this._slider(1.0, () => this._onBrightness());

        this._direction = new PopupMenu.PopupSwitchMenuItem('Reverse direction', false);
        this._direction.connect('toggled', (_i, on) => this._onDirection(on));
        this._body.addMenuItem(this._direction);
    }

    _label(text) {
        return new PopupMenu.PopupMenuItem(text, {
            reactive: false, can_focus: false, style_class: 'omen-section-label',
        });
    }

    _slider(initial, onChange) {
        const slider = new Slider(initial);
        slider.connect('notify::value', onChange);
        const bin = new St.Bin({
            style_class: 'slider-bin', child: slider, reactive: true,
            can_focus: true, x_expand: true, y_align: Clutter.ActorAlign.CENTER,
        });
        const item = new PopupMenu.PopupBaseMenuItem({reactive: false});
        item.add_child(bin);
        this._body.addMenuItem(item);
        return slider;
    }

    _colorGrid() {
        const item = new PopupMenu.PopupBaseMenuItem({reactive: false, can_focus: false});
        const row = new St.BoxLayout({style_class: 'omen-swatch-row', x_expand: true});
        for (const hex of PRESET_COLORS) {
            const swatch = new St.Button({
                style_class: 'omen-swatch',
                style: `background-color: #${hex};`,
                can_focus: true,
            });
            swatch.connect('clicked', () => this._setColor(hex));
            row.add_child(swatch);
        }
        item.add_child(row);
        return item;
    }

    _colorEntryItem() {
        const item = new PopupMenu.PopupBaseMenuItem({reactive: false, can_focus: false});
        const box = new St.BoxLayout({x_expand: true});
        this._entry = new St.Entry({
            hint_text: 'RRGGBB', can_focus: true, x_expand: true,
            style_class: 'omen-color-entry',
        });
        this._entry.clutter_text.connect('activate', () => this._applyEntry());
        const apply = new St.Button({
            label: 'Apply', style_class: 'button omen-apply-button', can_focus: true,
        });
        apply.connect('clicked', () => this._applyEntry());
        box.add_child(this._entry);
        box.add_child(apply);
        item.add_child(box);
        return item;
    }

    // ---- D-Bus ----

    _setAvailable(available) {
        this._available = available;
        this._offline.visible = !available;
        (this._body.actor ?? this._body).visible = available;
        if (available && this.menu.isOpen)
            this._refreshState();
        this.sync();
    }

    async _call(method, signature, args) {
        const reply = await new Promise((resolve, reject) => {
            Gio.DBus.system.call(BUS, PATH, BUS, method,
                signature ? new GLib.Variant(signature, args) : null, null,
                Gio.DBusCallFlags.NONE, 10000, this._cancellable,
                (bus, res) => {
                    try {
                        resolve(bus.call_finish(res));
                    } catch (e) {
                        reject(e);
                    }
                });
        });
        return reply.deepUnpack()[0];
    }

    _fail(what, e) {
        if (e.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
            return;
        logError(e, `OMEN Control: ${what}`);
        Main.notifyError(`${what} not changed`, e.message);
    }

    // ---- fans ----

    _fanCurrent() {
        const dir = findHwmon();
        const mode = dir ? readText(`${dir}/pwm1_enable`) : null;
        if (mode === '0')
            return 'max';
        if (mode === '1')
            return this._manual ?? 'manual';
        return mode === '2' ? 'auto' : null;
    }

    // In custom mode, [0, 0] means the daemon is running the fan curve.
    _manualProfile(state) {
        if (state.fan_mode !== 'custom' || !Array.isArray(state.fan_rpm))
            return null;
        const targets = state.fan_rpm.filter(rpm => rpm > 0);
        if (targets.length === 0)
            return 'custom';
        return FAN_PROFILES.find(p => targets.every(rpm => rpm === p.rpm))?.id ?? null;
    }

    sync() {
        const id = this._fanCurrent();
        for (const [key, item] of this._fanItems) {
            item.setOrnament(key === id
                ? PopupMenu.Ornament.CHECK : PopupMenu.Ornament.NONE);
        }
        const profile = FAN_PROFILES.find(p => p.id === id);
        const fan = profile?.short ?? (id === 'manual' ? 'Manual' : 'N/A');
        if (this._available) {
            this.title = `Fans: ${fan}`;
            this.subtitle = `Lights: ${this._lightText()}`;
        } else {
            this.title = 'OMEN';
            this.subtitle = 'Daemon offline';
        }
        this.checked = this._available && id !== null && id !== 'auto';
    }

    _lightText() {
        const st = this._state;
        if (!st)
            return '...';
        if (!st.power)
            return 'Off';
        return MODES.find(([k]) => k === st.mode)?.[1] ?? st.mode;
    }

    async _applyFan(profile) {
        if (this._busy)
            return;
        this._busy = true;
        try {
            if (profile.rpm) {
                // Setting a target switches the driver to manual by itself.
                for (const fan of [1, 2])
                    await this._call('SetFanTarget', '(ii)', [fan, profile.rpm]);
            } else {
                await this._call('SetFanMode', '(s)', [profile.id === 'custom' ? 'custom' : profile.id]);
            }
            this._manual = profile.rpm || profile.id === 'custom' ? profile.id : null;
        } catch (e) {
            this._fail('Fan profile', e);
        }
        this._busy = false;
        this.sync();
    }

    // ---- lighting ----

    _refreshState() {
        if (!this._available)
            return;
        this._call('GetState', null, []).then(json => {
            this._applyState(JSON.parse(json));
        }).catch(e => {
            if (!e.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
                logError(e, 'OMEN Control: GetState failed');
        });
    }

    _setModeLabel(mode) {
        this._modeSub.label.text = `Mode: ${MODES.find(([k]) => k === mode)?.[1] ?? mode}`;
        for (const [key, item] of Object.entries(this._modeItems))
            item.setOrnament(key === mode ? PopupMenu.Ornament.DOT : PopupMenu.Ornament.NONE);
    }

    _applyState(state) {
        this._state = state;
        this._applying = true;
        this._power.setToggleState(!!state.power);
        this._setModeLabel(state.mode);
        this._speed.value = Math.max(0, Math.min(100, state.speed)) / 100;
        this._brightness.value = Math.max(0, Math.min(100, state.brightness)) / 100;
        this._direction.setToggleState(state.direction === 'rtl');
        this._manual = this._manualProfile(state);
        const primary = Array.isArray(state.colors) && state.colors.length > 0
            ? state.colors[0] : null;
        if (primary && HEX_RE.test(primary))
            this._tint(primary);
        this._applying = false;
        this.sync();
    }

    // The tile icon takes the keyboard colour, like the old panel icon did.
    _tint(hex) {
        this._icon?.set_style(`color: #${hex};`);
    }

    _debounce(fn, ms = 200) {
        if (this._debounceId)
            GLib.source_remove(this._debounceId);
        this._debounceId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
            this._debounceId = null;
            fn();
            return GLib.SOURCE_REMOVE;
        });
    }

    _global(power, brightness, direction) {
        this._call('SetGlobal', '(bis)', [power, brightness, direction])
            .catch(e => this._fail('Keyboard lighting', e));
    }

    _onPower(on) {
        if (this._applying || !this._state)
            return;
        this._state.power = on;
        this.sync();
        this._global(on, this._state.brightness, this._state.direction);
    }

    _onDirection(reversed) {
        if (this._applying || !this._state)
            return;
        this._state.direction = reversed ? 'rtl' : 'ltr';
        this._global(this._state.power, this._state.brightness, this._state.direction);
    }

    _onBrightness() {
        if (this._applying || !this._state)
            return;
        const b = Math.round(this._brightness.value * 100);
        this._state.brightness = b;
        this._debounce(() => this._global(this._state.power, b, this._state.direction));
    }

    _onSpeed() {
        if (this._applying || !this._state)
            return;
        const s = Math.round(this._speed.value * 100);
        this._state.speed = s;
        this._debounce(() => this._call('SetMode', '(si)', [this._state.mode, s])
            .catch(e => this._fail('Keyboard mode', e)));
    }

    _onMode(mode) {
        if (!this._state)
            return;
        this._state.mode = mode;
        this._setModeLabel(mode);
        this.sync();
        this._call('SetMode', '(si)', [mode, this._state.speed])
            .catch(e => this._fail('Keyboard mode', e));
    }

    _setColor(hex) {
        this._tint(hex);
        this._call('SetColor', '(is)', [8, hex]).catch(e => this._fail('Keyboard colour', e));
        // A static colour overrides the animated mode in the daemon.
        if (this._state) {
            this._state.mode = 'static';
            this._setModeLabel('static');
            this.sync();
        }
    }

    _applyEntry() {
        const text = this._entry.get_text().trim().replace(/^#/, '');
        if (!HEX_RE.test(text)) {
            this._entry.style_class = 'omen-color-entry omen-color-entry-error';
            return;
        }
        this._entry.style_class = 'omen-color-entry';
        this._setColor(text.toUpperCase());
    }

    // ---- polling while open ----

    _startPolling() {
        this._stopPolling();
        this._pollId = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, POLL_SECONDS, () => {
            this._refreshState();
            this.sync();
            return GLib.SOURCE_CONTINUE;
        });
    }

    _stopPolling() {
        if (this._pollId) {
            GLib.source_remove(this._pollId);
            this._pollId = null;
        }
    }

    destroy() {
        this._cancellable.cancel();
        this._stopPolling();
        if (this._debounceId) {
            GLib.source_remove(this._debounceId);
            this._debounceId = null;
        }
        if (this._watchId) {
            Gio.DBus.unwatch_name(this._watchId);
            this._watchId = null;
        }
        super.destroy();
    }
});

export default class OmenControlExtension extends Extension {
    enable() {
        this._indicator = new SystemIndicator();
        this._indicator.quickSettingsItems.push(new OmenToggle());
        Main.panel.statusArea.quickSettings.addExternalIndicator(this._indicator);
    }

    disable() {
        this._indicator.quickSettingsItems.forEach(item => item.destroy());
        this._indicator.destroy();
        this._indicator = null;
    }
}
