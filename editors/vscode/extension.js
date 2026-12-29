'use strict';

const cp = require('child_process');
const fs = require('fs');
const path = require('path');

let vscode = null;
try {
  vscode = require('vscode');
} catch {
  // Allows unit/integration tests to load helpers outside a VS Code host.
}

function frameMessage(obj) {
  const body = Buffer.from(JSON.stringify(obj), 'utf8');
  const header = Buffer.from(`Content-Length: ${body.length}\r\n\r\n`, 'ascii');
  return Buffer.concat([header, body]);
}

function parseMessages(buffer) {
  const messages = [];
  let offset = 0;

  while (offset < buffer.length) {
    const headerEnd = buffer.indexOf('\r\n\r\n', offset, 'ascii');
    if (headerEnd === -1) break;

    const headerText = buffer.subarray(offset, headerEnd).toString('ascii');
    const match = /Content-Length:\s*(\d+)/i.exec(headerText);
    if (!match) {
      offset = headerEnd + 4;
      continue;
    }

    const contentLength = parseInt(match[1], 10);
    const bodyStart = headerEnd + 4;
    const bodyEnd = bodyStart + contentLength;
    if (buffer.length < bodyEnd) break;

    const bodyText = buffer.subarray(bodyStart, bodyEnd).toString('utf8');
    try {
      messages.push(JSON.parse(bodyText));
    } catch {
      // Skip malformed frames rather than crashing the extension host.
    }
    offset = bodyEnd;
  }

  return { messages, remaining: buffer.subarray(offset) };
}

function isExecutableFile(candidate) {
  try {
    return fs.statSync(candidate).isFile();
  } catch {
    return false;
  }
}

function resolveKestrelPath(configuredPath) {
  const raw = (configuredPath || 'kestrel').trim() || 'kestrel';
  const hasSeparator = raw.includes('/') || raw.includes('\\') || path.isAbsolute(raw);

  if (hasSeparator) {
    return isExecutableFile(raw) ? raw : null;
  }

  const envPath = process.env.PATH || process.env.Path || '';
  const dirs = envPath.split(path.delimiter).filter(Boolean);
  const candidates = process.platform === 'win32' && !raw.toLowerCase().endsWith('.exe')
    ? [raw, `${raw}.exe`]
    : [raw];

  for (const dir of dirs) {
    for (const name of candidates) {
      const full = path.join(dir, name);
      if (isExecutableFile(full)) {
        return full;
      }
    }
  }

  return null;
}

class KestrelLspClient {
  constructor(command, onDiagnostics, onError) {
    this.command = command;
    this.onDiagnostics = onDiagnostics || (() => {});
    this.onError = onError || (() => {});
    this.proc = null;
    this.buffer = Buffer.alloc(0);
    this.nextId = 1;
    this.pending = new Map();
    this.stopped = false;
  }

  start() {
    if (this.proc) return;
    this.stopped = false;
    this.proc = cp.spawn(this.command, ['lsp'], {
      stdio: ['pipe', 'pipe', 'pipe'],
      windowsHide: true,
    });

    this.proc.stdout.on('data', (chunk) => {
      this.buffer = Buffer.concat([this.buffer, chunk]);
      const parsed = parseMessages(this.buffer);
      this.buffer = parsed.remaining;
      for (const msg of parsed.messages) {
        this._handleMessage(msg);
      }
    });

    this.proc.stderr.on('data', (chunk) => {
      const text = chunk.toString('utf8').trim();
      if (text) this.onError(text);
    });

    this.proc.on('error', (err) => {
      if (!this.stopped) this.onError(err.message);
    });

    this.proc.on('exit', () => {
      for (const entry of this.pending.values()) {
        entry.reject(new Error('kestrel lsp exited'));
      }
      this.pending.clear();
      this.proc = null;
    });
  }

  _handleMessage(msg) {
    if (typeof msg.id === 'number' && this.pending.has(msg.id)) {
      const entry = this.pending.get(msg.id);
      this.pending.delete(msg.id);
      entry.resolve(msg.result);
      return;
    }

    if (msg.method === 'textDocument/publishDiagnostics' && msg.params) {
      this.onDiagnostics(msg.params.uri, msg.params.diagnostics || []);
    }
  }

  sendRequest(method, params) {
    if (!this.proc) return Promise.reject(new Error('kestrel lsp is not running'));
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.proc.stdin.write(frameMessage({ jsonrpc: '2.0', id, method, params }));
    });
  }

  sendNotification(method, params) {
    if (!this.proc) return;
    this.proc.stdin.write(frameMessage({ jsonrpc: '2.0', method, params }));
  }

  async initialize(rootUri) {
    this.start();
    const result = await this.sendRequest('initialize', {
      processId: process.pid,
      rootUri: rootUri || null,
      capabilities: {},
    });
    this.sendNotification('initialized', {});
    return result;
  }

  didOpen(uri, text, version) {
    this.sendNotification('textDocument/didOpen', {
      textDocument: { uri, languageId: 'kestrel', version: version || 1, text },
    });
  }

  didChange(uri, text, version) {
    this.sendNotification('textDocument/didChange', {
      textDocument: { uri, version: version || 1 },
      contentChanges: [{ text }],
    });
  }

  didClose(uri) {
    this.sendNotification('textDocument/didClose', {
      textDocument: { uri },
    });
  }

  async stop() {
    if (!this.proc) return;
    this.stopped = true;
    const proc = this.proc;
    try {
      await Promise.race([
        this.sendRequest('shutdown', null),
        new Promise((resolve) => setTimeout(resolve, 1000)),
      ]);
      this.sendNotification('exit', null);
    } catch {
      // Ignore shutdown errors when tearing down.
    }
    try {
      proc.kill();
    } catch {
      // Already exited.
    }
    this.proc = null;
  }
}

let lspClient = null;
let diagnostics = null;
let runTerminal = null;
let missingWarned = false;

function getConfiguredPath() {
  return vscode.workspace.getConfiguration('kestrel').get('path', 'kestrel');
}

function showMissingExecutableMessage(configuredPath) {
  const detail = configuredPath && configuredPath !== 'kestrel'
    ? `Could not find Kestrel executable at "${configuredPath}".`
    : 'Could not find "kestrel" on PATH.';
  const message = `${detail} Download Kestrel and set "kestrel.path" in Settings to the path of kestrel.exe.`;

  vscode.window.showErrorMessage(message, 'Open Settings').then((choice) => {
    if (choice === 'Open Settings') {
      vscode.commands.executeCommand('workbench.action.openSettings', 'kestrel.path');
    }
  });
}

function getOrWarnKestrelPath() {
  const configured = getConfiguredPath();
  const resolved = resolveKestrelPath(configured);
  if (!resolved) {
    showMissingExecutableMessage(configured);
    return null;
  }
  missingWarned = false;
  return resolved;
}

function applyDiagnostics(uriString, lspDiags) {
  if (!diagnostics) return;
  const uri = vscode.Uri.parse(uriString);
  const vsDiags = lspDiags.map((d) => {
    const startLine = d.range && d.range.start ? d.range.start.line : 0;
    const startChar = d.range && d.range.start ? d.range.start.character : 0;
    const endLine = d.range && d.range.end ? d.range.end.line : startLine;
    const endChar = d.range && d.range.end ? d.range.end.character : startChar + 1;
    const range = new vscode.Range(startLine, startChar, endLine, endChar);
    const diag = new vscode.Diagnostic(range, d.message || 'Error', vscode.DiagnosticSeverity.Error);
    diag.source = d.source || 'kestrel';
    return diag;
  });
  diagnostics.set(uri, vsDiags);
}

async function restartLsp() {
  if (lspClient) {
    await lspClient.stop();
    lspClient = null;
  }
  if (diagnostics) diagnostics.clear();

  const configured = getConfiguredPath();
  const resolved = resolveKestrelPath(configured);
  if (!resolved) {
    if (!missingWarned) {
      missingWarned = true;
      showMissingExecutableMessage(configured);
    }
    return;
  }
  missingWarned = false;

  const folders = vscode.workspace.workspaceFolders;
  const rootUri = folders && folders.length > 0 ? folders[0].uri.toString() : null;

  const client = new KestrelLspClient(
    resolved,
    (uri, list) => applyDiagnostics(uri, list),
    (errText) => console.error(`[kestrel-lsp] ${errText}`),
  );
  lspClient = client;

  try {
    await client.initialize(rootUri);
  } catch (err) {
    showMissingExecutableMessage(resolved);
    console.error(`[kestrel-lsp] failed to initialize: ${err.message}`);
    await client.stop();
    if (lspClient === client) lspClient = null;
    return;
  }

  for (const doc of vscode.workspace.textDocuments) {
    if (doc.languageId === 'kestrel') {
      client.didOpen(doc.uri.toString(), doc.getText(), doc.version);
    }
  }
}

function getActiveKestrelDocument() {
  const editor = vscode.window.activeTextEditor;
  if (!editor || editor.document.languageId !== 'kestrel') {
    vscode.window.showWarningMessage('Open a .ks file first.');
    return null;
  }
  return editor.document;
}

async function runActiveFile() {
  const doc = getActiveKestrelDocument();
  if (!doc) return;
  const kestrel = getOrWarnKestrelPath();
  if (!kestrel) return;

  if (doc.isDirty) {
    await doc.save();
  }

  if (!runTerminal || runTerminal.exitStatus !== undefined) {
    runTerminal = vscode.window.createTerminal('Kestrel');
  }
  runTerminal.show(true);

  const filePath = doc.uri.fsPath;
  const cmd = process.platform === 'win32'
    ? `& "${kestrel}" run "${filePath}"`
    : `"${kestrel}" run "${filePath}"`;
  runTerminal.sendText(cmd, true);
}

async function formatActiveFile() {
  const doc = getActiveKestrelDocument();
  if (!doc) return;
  const kestrel = getOrWarnKestrelPath();
  if (!kestrel) return;

  if (doc.isDirty) {
    await doc.save();
  }

  cp.execFile(kestrel, ['fmt', doc.uri.fsPath], { windowsHide: true }, (err, _stdout, stderr) => {
    if (err) {
      const detail = (stderr || err.message || '').trim();
      vscode.window.showErrorMessage(`Kestrel format failed: ${detail}`);
    }
  });
}

function activate(context) {
  diagnostics = vscode.languages.createDiagnosticCollection('kestrel');
  context.subscriptions.push(diagnostics);

  context.subscriptions.push(
    vscode.commands.registerCommand('kestrel.runFile', runActiveFile),
    vscode.commands.registerCommand('kestrel.formatFile', formatActiveFile),
    vscode.workspace.onDidOpenTextDocument((doc) => {
      if (doc.languageId === 'kestrel' && lspClient) {
        lspClient.didOpen(doc.uri.toString(), doc.getText(), doc.version);
      }
    }),
    vscode.workspace.onDidChangeTextDocument((event) => {
      if (event.document.languageId === 'kestrel' && lspClient) {
        lspClient.didChange(
          event.document.uri.toString(),
          event.document.getText(),
          event.document.version,
        );
      }
    }),
    vscode.workspace.onDidCloseTextDocument((doc) => {
      if (doc.languageId === 'kestrel') {
        if (lspClient) lspClient.didClose(doc.uri.toString());
        if (diagnostics) diagnostics.delete(doc.uri);
      }
    }),
    vscode.workspace.onDidChangeConfiguration((event) => {
      if (event.affectsConfiguration('kestrel.path')) {
        restartLsp();
      }
    }),
    vscode.window.onDidCloseTerminal((term) => {
      if (term === runTerminal) runTerminal = null;
    }),
  );

  restartLsp();
}

async function deactivate() {
  if (lspClient) {
    await lspClient.stop();
    lspClient = null;
  }
}

module.exports = {
  activate,
  deactivate,
  KestrelLspClient,
  resolveKestrelPath,
  frameMessage,
  parseMessages,
};
