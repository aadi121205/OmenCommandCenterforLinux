import GObject from 'gi://GObject';
import Gio from 'gi://Gio';

import { Extension } from 'resource:///org/gnome/shell/extensions/extension.js';
import * as QuickSettings from 'resource:///org/gnome/shell/ui/quickSettings.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const TAILSCALE_BIN = '/usr/bin/tailscale';

function runTailscale(args) {
    return new Promise((resolve, reject) => {
        try {
            const proc = Gio.Subprocess.new(
                [TAILSCALE_BIN, ...args],
                Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_PIPE);
            proc.communicate_utf8_async(null, null, (p, res) => {
                try {
                    const [, stdout, stderr] = p.communicate_utf8_finish(res);
                    if (!p.get_successful()) {
                        reject(new Error(stderr.trim() || `tailscale ${args.join(' ')} failed`));
                        return;
                    }
                    resolve(stdout);
                } catch (e) {
                    reject(e);
                }
            });
        } catch (e) {
            reject(e);
        }
    });
}

// Devices that advertise themselves as usable exit nodes for us. This only
// reads Tailscale's already-synced local state (no network probing), so it
// is cheap — but we still only call it when the menu is opened rather than
// on a timer, to keep background CPU usage at zero.
async function getExitNodeCandidates() {
    const out = await runTailscale(['status', '--json']);
    const status = JSON.parse(out);
    const peers = Object.values(status.Peer ?? {});

    return peers
        .filter(peer => peer.ExitNodeOption)
        .map(peer => {
            const dnsName = peer.DNSName ? peer.DNSName.replace(/\.$/, '') : '';
            return {
                id: dnsName || peer.HostName,
                displayName: peer.HostName,
                online: !!peer.Online,
                active: !!peer.ExitNode,
            };
        })
        .sort((a, b) => a.displayName.localeCompare(b.displayName));
}

const TailscaleToggle = GObject.registerClass(
class TailscaleToggle extends QuickSettings.QuickMenuToggle {
    _init() {
        super._init({
            title: 'Tailscale VPN',
            subtitle: 'Exit node off',
            iconName: 'network-vpn-symbolic',
            toggleMode: true,
        });

        this._activeNode = null;
        this._nodeItems = new Map();
        this._refreshing = false;

        this.menu.setHeader('network-vpn-symbolic', 'Exit Node');

        this._noneItem = new PopupMenu.PopupMenuItem('None (off)');
        this._noneItem.connect('activate', () => this._selectNode(null));
        this.menu.addMenuItem(this._noneItem);

        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        this._nodeSection = new PopupMenu.PopupMenuSection();
        this.menu.addMenuItem(this._nodeSection);

        this._placeholderItem = new PopupMenu.PopupMenuItem('Loading devices…', { reactive: false });
        this._nodeSection.addMenuItem(this._placeholderItem);

        this.connect('clicked', this._onToggled.bind(this));

        // Refresh the device list only when the dropdown is actually opened
        // (click on the arrow) — no periodic polling in the background.
        this.menu.connect('open-state-changed', (menu, open) => {
            if (open)
                this._refresh();
        });

        // One-time check at startup so the toggle reflects reality
        // immediately after login/reload, without any recurring timer.
        this._refresh();
    }

    _onToggled() {
        const enabling = this.checked;

        if (!enabling) {
            this._selectNode(null);
            return;
        }

        if (this._activeNode) {
            this._selectNode(this._activeNode);
        } else {
            // Nothing picked yet — don't guess, let the user choose one.
            this.checked = false;
            this.menu.open(true);
        }
    }

    async _selectNode(nodeId) {
        const cmd = ['set', `--exit-node=${nodeId ?? ''}`];

        try {
            await runTailscale(cmd);
            this._activeNode = nodeId;
            this.checked = !!nodeId;
            this.subtitle = nodeId ? `Via ${nodeId}` : 'Exit node off';
            this._updateOrnaments();
        } catch (e) {
            logError(e);
            this.checked = !!this._activeNode;
            this.subtitle = 'Error — check sudoers';
        }
    }

    _updateOrnaments() {
        this._noneItem.setOrnament(
            this._activeNode ? PopupMenu.Ornament.NONE : PopupMenu.Ornament.CHECK);

        for (const [id, item] of this._nodeItems) {
            item.setOrnament(
                id === this._activeNode ? PopupMenu.Ornament.CHECK : PopupMenu.Ornament.NONE);
        }
    }

    async _refresh() {
        if (this._refreshing)
            return;
        this._refreshing = true;

        try {
            const candidates = await getExitNodeCandidates();

            this._nodeSection.removeAll();
            this._nodeItems.clear();

            if (candidates.length === 0) {
                const item = new PopupMenu.PopupMenuItem('No exit nodes advertised', { reactive: false });
                this._nodeSection.addMenuItem(item);
            }

            let active = null;
            for (const node of candidates) {
                const label = node.online ? node.displayName : `${node.displayName} (offline)`;
                const item = new PopupMenu.PopupMenuItem(label);
                item.setSensitive(node.online);
                item.connect('activate', () => this._selectNode(node.id));
                this._nodeSection.addMenuItem(item);
                this._nodeItems.set(node.id, item);

                if (node.active)
                    active = node.id;
            }

            this._activeNode = active;
            this.checked = !!active;
            this.subtitle = active ? `Via ${active}` : 'Exit node off';
            this._updateOrnaments();
        } catch (e) {
            logError(e);
            this._nodeSection.removeAll();
            this._nodeItems.clear();
            const item = new PopupMenu.PopupMenuItem('Failed to load devices', { reactive: false });
            this._nodeSection.addMenuItem(item);
        } finally {
            this._refreshing = false;
        }
    }
});

const TailscaleIndicator = GObject.registerClass(
class TailscaleIndicator extends QuickSettings.SystemIndicator {
    _init() {
        super._init();
        this._toggle = new TailscaleToggle();
        this.quickSettingsItems.push(this._toggle);
    }
});

export default class TailscaleExitNodeExtension extends Extension {
    enable() {
        this._indicator = new TailscaleIndicator();
        Main.panel.statusArea.quickSettings.addExternalIndicator(this._indicator);
    }

    disable() {
        this._indicator?.quickSettingsItems.forEach(item => item.destroy());
        this._indicator?.destroy();
        this._indicator = null;
    }
}
