// Mutter always stretches maximized windows to the work area, so inset the work
// area with invisible struts. Fullscreen windows ignore struts.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const GAP = 10;
const TILING_UUID = 'tilingshell@ferrarodomenico.com';

export default class MaximizeGaps extends Extension {
    enable() {
        this._struts = [];
        // Tiling Shell's outer gap would stack on top of ours
        this._tiling = this._tilingSettings();
        if (this._tiling?.get_uint('outer-gaps'))
            this._tiling.set_uint('outer-gaps', 0);

        Main.layoutManager.connectObject('monitors-changed', () => this._queue(), this);
        Main.layoutManager.panelBox.connectObject('notify::allocation', () => this._queue(), this);
        this._queue();
    }

    disable() {
        Main.layoutManager.disconnectObject(this);
        Main.layoutManager.panelBox.disconnectObject(this);
        if (this._idle)
            GLib.source_remove(this._idle);
        this._idle = 0;
        this._clear();
        // Screen lock: Tiling Shell is already down and we come back on unlock
        if (!Main.sessionMode.isLocked)
            this._tiling?.set_uint('outer-gaps', GAP);
        this._tiling = null;
    }

    _tilingSettings() {
        const dir = Main.extensionManager.lookup(TILING_UUID)?.dir ??
            this.dir.get_parent().get_child(TILING_UUID);
        const schemas = dir.get_child('schemas');
        if (!schemas.query_exists(null))
            return null;
        const source = Gio.SettingsSchemaSource.new_from_directory(
            schemas.get_path(), Gio.SettingsSchemaSource.get_default(), false);
        const schema = source.lookup('org.gnome.shell.extensions.tilingshell', true);
        return schema ? new Gio.Settings({settings_schema: schema}) : null;
    }

    _queue() {
        this._idle ||= GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
            this._idle = 0;
            this._build();
            return GLib.SOURCE_REMOVE;
        });
    }

    _clear() {
        for (const actor of this._struts) {
            Main.layoutManager.removeChrome(actor);
            actor.destroy();
        }
        this._struts = [];
    }

    _build() {
        this._clear();
        const panel = Main.layoutManager.panelBox;
        for (const m of Main.layoutManager.monitors) {
            // The top strut has to reach past the panel to add any gap
            const onPanel = panel.visible && panel.y === m.y && panel.x === m.x;
            const top = (onPanel ? panel.height : 0) + GAP;
            this._add(m.x, m.y, m.width, top);
            this._add(m.x, m.y + m.height - GAP, m.width, GAP);
            this._add(m.x, m.y, GAP, m.height);
            this._add(m.x + m.width - GAP, m.y, GAP, m.height);
        }
    }

    _add(x, y, width, height) {
        const actor = new St.Widget({x, y, width, height, reactive: false});
        Main.layoutManager.addChrome(actor, {affectsStruts: true});
        this._struts.push(actor);
    }
}
