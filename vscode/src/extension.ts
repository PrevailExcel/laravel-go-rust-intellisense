import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import {
    LanguageClient,
    LanguageClientOptions,
    ServerOptions,
    TransportKind,
} from 'vscode-languageclient/node';

const SECTION = 'laravelGoRust';
const STATUS = 'laravelGoRust/status';
const REFRESH = 'laravel-go-rust.refreshRoutes';

interface ProjectStatus {
    root: string;
    framework: string;
    version: string | null;
    routes: number;
    pages: number;
    views: number;
    routeList: 'running' | 'ok' | 'failed' | 'pending' | 'off';
    message: string | null;
}

let client: LanguageClient | undefined;
let statusItem: vscode.StatusBarItem;
let output: vscode.OutputChannel;

export async function activate(context: vscode.ExtensionContext): Promise<void> {
    output = vscode.window.createOutputChannel('Laravel Go & Rust');
    statusItem = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 10);
    statusItem.command = 'laravelGoRust.showOutput';
    context.subscriptions.push(output, statusItem);

    context.subscriptions.push(
        vscode.commands.registerCommand('laravelGoRust.showOutput', () => output.show()),
        vscode.commands.registerCommand('laravelGoRust.restart', async () => {
            await stop();
            await start(context);
        }),
        vscode.commands.registerCommand('laravelGoRust.refreshRoutes', async () => {
            if (!client) {
                return;
            }
            await client.sendRequest('workspace/executeCommand', { command: REFRESH, arguments: [] });
        }),
        vscode.workspace.onDidChangeConfiguration(async (e) => {
            if (e.affectsConfiguration(`${SECTION}.serverPath`)) {
                await vscode.commands.executeCommand('laravelGoRust.restart');
            }
        }),
    );

    if (await hasLaravelApp()) {
        await start(context);
    }
}

export async function deactivate(): Promise<void> {
    await stop();
}

/** Only start for workspaces that hold a Laravel Go or Laravel Rust app. */
async function hasLaravelApp(): Promise<boolean> {
    const files = await vscode.workspace.findFiles('{**/go.mod,**/Cargo.toml}', '**/{node_modules,vendor,target}/**', 50);
    for (const file of files) {
        try {
            const text = Buffer.from(await vscode.workspace.fs.readFile(file)).toString('utf8');
            if (text.includes('go.laravel.com') || text.includes('laravel-rust')) {
                return true;
            }
        } catch {
            // Unreadable file: skip it.
        }
    }
    return false;
}

function serverPath(context: vscode.ExtensionContext): string | undefined {
    const configured = vscode.workspace.getConfiguration(SECTION).get<string>('serverPath')?.trim();
    if (configured) {
        return configured;
    }
    const exe = process.platform === 'win32' ? 'laravel-go-rust-ls.exe' : 'laravel-go-rust-ls';
    const bundled = context.asAbsolutePath(path.join('server', exe));
    if (fs.existsSync(bundled)) {
        try {
            fs.chmodSync(bundled, 0o755);
        } catch {
            // Read-only install: it is executable already or will fail clearly.
        }
        return bundled;
    }
    for (const dir of (process.env.PATH ?? '').split(path.delimiter)) {
        const candidate = path.join(dir, exe);
        if (dir && fs.existsSync(candidate)) {
            return candidate;
        }
    }
    return undefined;
}

function settings(): Record<string, unknown> {
    const c = vscode.workspace.getConfiguration(SECTION);
    return {
        routeList: c.get<boolean>('routeList', true),
        routeListCommand: c.get<string>('routeListCommand', '') || null,
        routeListTimeoutSecs: c.get<number>('routeListTimeoutSecs', 300),
        envInfo: c.get<boolean>('envInfo', true),
    };
}

async function start(context: vscode.ExtensionContext): Promise<void> {
    const command = serverPath(context);
    if (!command) {
        const choice = await vscode.window.showErrorMessage(
            'Laravel Go & Rust IntelliSense could not find the laravel-go-rust-ls binary. Install it or set its path.',
            'Open settings',
            'Download',
        );
        if (choice === 'Open settings') {
            await vscode.commands.executeCommand('workbench.action.openSettings', `${SECTION}.serverPath`);
        } else if (choice === 'Download') {
            await vscode.env.openExternal(
                vscode.Uri.parse('https://github.com/PrevailExcel/laravel-go-rust-intellisense/releases/latest'),
            );
        }
        return;
    }

    const serverOptions: ServerOptions = {
        run: { command, transport: TransportKind.stdio },
        debug: { command, transport: TransportKind.stdio },
    };
    const clientOptions: LanguageClientOptions = {
        documentSelector: [
            { scheme: 'file', language: 'go' },
            { scheme: 'file', language: 'rust' },
            { scheme: 'file', language: 'html', pattern: '**/resources/views/**' },
            { scheme: 'file', pattern: '**/resources/views/**/*.html' },
        ],
        initializationOptions: settings(),
        synchronize: {
            configurationSection: SECTION,
            fileEvents: [
                vscode.workspace.createFileSystemWatcher('**/resources/js/pages/**'),
                vscode.workspace.createFileSystemWatcher('**/resources/views/**'),
                vscode.workspace.createFileSystemWatcher('**/.env*'),
                vscode.workspace.createFileSystemWatcher('**/*.{go,rs}'),
                vscode.workspace.createFileSystemWatcher('**/{go.mod,Cargo.toml,Cargo.lock}'),
            ],
        },
        outputChannel: output,
    };

    client = new LanguageClient('laravelGoRust', 'Laravel Go & Rust IntelliSense', serverOptions, clientOptions);
    client.onNotification(STATUS, (status: { projects: ProjectStatus[] }) => showStatus(status.projects));
    try {
        await client.start();
    } catch (err) {
        output.appendLine(`Failed to start ${command}: ${String(err)}`);
        void vscode.window.showErrorMessage(`Laravel Go & Rust IntelliSense failed to start: ${String(err)}`);
        client = undefined;
    }
}

async function stop(): Promise<void> {
    if (client) {
        const c = client;
        client = undefined;
        await c.stop();
    }
    statusItem?.hide();
}

function showStatus(projects: ProjectStatus[]): void {
    if (projects.length === 0) {
        statusItem.hide();
        return;
    }
    const p = projects[0];
    const icon = {
        running: '$(sync~spin)',
        ok: '$(check)',
        failed: '$(warning)',
        pending: '$(circle-outline)',
        off: '$(circle-slash)',
    }[p.routeList];
    const label = projects.length > 1 ? `${projects.length} Laravel apps` : `${p.framework} ${p.version ?? ''}`.trim();
    statusItem.text = `${icon} ${label}`;
    const lines = projects.map((x) => {
        const state = {
            running: 'route:list is running',
            ok: 'routes from route:list',
            failed: `route:list failed: ${x.message ?? ''}`,
            pending: 'route:list pending',
            off: 'route:list off (static routes only)',
        }[x.routeList];
        return `${x.framework} ${x.version ?? ''} at ${x.root}\n${x.routes} routes, ${x.pages} pages, ${x.views} views\n${state}`;
    });
    statusItem.tooltip = new vscode.MarkdownString(
        lines.join('\n\n---\n\n') + '\n\nClick for the output log. Run "Laravel Go & Rust: Refresh routes" to rerun route:list.',
    );
    statusItem.show();
}
