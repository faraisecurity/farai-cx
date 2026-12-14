# Verify every exported workspace member is on the reviewed public allowlist.
import pathlib
import sys
import tomllib

PUBLIC_ALLOWED = ['farai-agent-roles', 'farai-ansi-escape', 'farai-api', 'farai-app-server-client', 'farai-app-server-daemon', 'farai-app-server-protocol', 'farai-app-server-protocol-noop-macros', 'farai-app-server-remote-client', 'farai-app-server-transport', 'farai-apply-patch', 'farai-arg0', 'farai-async-utils', 'farai-build-info', 'farai-cli', 'farai-client', 'farai-cloud-client', 'farai-config', 'farai-connectors', 'farai-context-fragments', 'farai-core-config', 'farai-core-plugin-common', 'farai-exec', 'farai-exec-server', 'farai-exec-server-protocol', 'farai-execpolicy', 'farai-execpolicy-rules', 'farai-experimental-api-macros', 'farai-extension-items', 'farai-features', 'farai-file-search', 'farai-file-system', 'farai-file-watcher', 'farai-git-utils', 'farai-guardian-budget-types', 'farai-history', 'farai-http-client', 'farai-http-headers-helper', 'farai-install-context', 'farai-keyring-store', 'farai-linux-sandbox', 'farai-lmstudio', 'farai-message-history', 'farai-model-provider-info', 'farai-mxc-sandbox', 'farai-network-policy-types', 'farai-network-proxy', 'farai-ollama', 'farai-otel', 'farai-platform-client', 'farai-plugin', 'farai-process-hardening', 'farai-protocol', 'farai-realtime-webrtc', 'farai-sandboxing', 'farai-secrets', 'farai-shell-command', 'farai-skills', 'farai-terminal-detection', 'farai-thread-context-ids', 'farai-tui', 'farai-uds', 'farai-user-input', 'farai-utils-absolute-path', 'farai-utils-approval-presets', 'farai-utils-cache', 'farai-utils-cached-str', 'farai-utils-cli', 'farai-utils-elapsed', 'farai-utils-fuzzy-match', 'farai-utils-home-dir', 'farai-utils-image', 'farai-utils-model-facing-id', 'farai-utils-oss', 'farai-utils-output-truncation', 'farai-utils-path', 'farai-utils-path-uri', 'farai-utils-plugins', 'farai-utils-process', 'farai-utils-pty', 'farai-utils-redacted-string', 'farai-utils-rustls-provider', 'farai-utils-sandbox-summary', 'farai-utils-sleep-inhibitor', 'farai-utils-stream-parser', 'farai-utils-string', 'farai-websocket-auth', 'farai-websocket-client', 'farai-windows-sandbox', 'farai-worktree']

root = pathlib.Path(__file__).resolve().parents[1] / 'farai-rs'
workspace = tomllib.loads((root / 'Cargo.toml').read_text())
unknown = []
for member in workspace['workspace']['members']:
    manifest = root / member / 'Cargo.toml'
    name = tomllib.loads(manifest.read_text())['package']['name']
    if name not in PUBLIC_ALLOWED:
        unknown.append(name)
if unknown:
    print('unreviewed crate in public closure: ' + ', '.join(sorted(unknown)), file=sys.stderr)
    sys.exit(1)
print('all workspace members are on the public allowlist')
