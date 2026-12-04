// Studio account card + AI assistant for the WofuDesk home page.
//
// Talks to Rust by running this same executable as a child process
// (`WofuDesk --wofu-ui <cmd>`, see src/wofu_account.rs) and reading one JSON
// object per line. No flutter_rust_bridge changes are needed, and a stuck
// request is cancelled by killing the child.
import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_hbb/common.dart' show MyTheme;

// ------------------------------------------------------------ bridge

class WofuCall {
  final Process process;
  late final Stream<Map<String, dynamic>> events;
  bool cancelled = false;
  WofuCall(this.process);
  void cancel() {
    cancelled = true;
    process.kill();
  }
}

class WofuBridge {
  static Future<WofuCall> start(List<String> args, {String? input}) async {
    final p = await Process.start(
        Platform.resolvedExecutable, ['--wofu-ui', ...args]);
    if (input != null) {
      p.stdin.add(utf8.encode(input));
    }
    await p.stdin.close();
    final stderrText = p.stderr.transform(utf8.decoder).join();
    final controller = StreamController<Map<String, dynamic>>();
    final call = WofuCall(p)..events = controller.stream;
    var sawEvent = false;
    p.stdout
        .transform(utf8.decoder)
        .transform(const LineSplitter())
        .listen((line) {
      final t = line.trim();
      if (!t.startsWith('{')) return; // ignore anything that is not ours
      try {
        final v = jsonDecode(t);
        if (v is Map<String, dynamic> && v['event'] is String) {
          sawEvent = true;
          controller.add(v);
        }
      } catch (_) {}
    }, onDone: () async {
      final code = await p.exitCode;
      if (call.cancelled) {
        controller.add({'event': 'error', 'kind': 'cancelled', 'message': '已取消'});
      } else if (!sawEvent) {
        final err = (await stderrText).trim();
        controller.add({
          'event': 'error',
          'kind': 'other',
          'message': '内部错误（退出码 $code）${err.isEmpty ? '' : '：$err'}',
        });
      }
      await controller.close();
    });
    return call;
  }

  /// Runs a command and returns its last event (done or error).
  static Future<Map<String, dynamic>> once(List<String> args) async {
    final call = await start(args);
    Map<String, dynamic> last = {'event': 'error', 'message': '无响应'};
    await for (final e in call.events) {
      last = e;
    }
    return last;
  }
}

// ------------------------------------------------------------ account card

class WofuAccountCard extends StatefulWidget {
  const WofuAccountCard({Key? key}) : super(key: key);

  @override
  State<WofuAccountCard> createState() => _WofuAccountCardState();
}

class _WofuAccountCardState extends State<WofuAccountCard> {
  Map<String, dynamic>? _account; // null = unknown yet
  WofuCall? _login;
  String? _note;
  bool _noteIsError = false;

  bool get _loggedIn => _account?['logged_in'] == true;

  @override
  void initState() {
    super.initState();
    _refresh();
  }

  @override
  void dispose() {
    _login?.cancel();
    super.dispose();
  }

  Future<void> _refresh() async {
    try {
      final r = await WofuBridge.once(['status']);
      if (!mounted) return;
      setState(() => _account =
          r['event'] == 'done' ? r : {'logged_in': false});
    } catch (_) {
      if (mounted) setState(() => _account = {'logged_in': false});
    }
  }

  void _say(String? text, {bool error = false}) {
    if (!mounted) return;
    setState(() {
      _note = text;
      _noteIsError = error;
    });
  }

  Future<void> _startLogin() async {
    _say('正在打开浏览器……');
    try {
      final call = await WofuBridge.start(['login']);
      setState(() => _login = call);
      await for (final e in call.events) {
        switch (e['event']) {
          case 'open':
            _say('请在浏览器中完成授权');
            break;
          case 'done':
            setState(() => _account = e);
            _say(null);
            break;
          case 'error':
            if (e['kind'] == 'cancelled') {
              _say(null);
            } else if (e['kind'] == 'denied') {
              _say('你取消了授权');
            } else {
              _say('${e['message']}', error: true);
            }
            break;
        }
      }
    } catch (e) {
      _say('无法启动登录：$e', error: true);
    } finally {
      if (mounted) setState(() => _login = null);
    }
  }

  Future<void> _logout() async {
    _say('正在退出……');
    final r = await WofuBridge.once(['logout']);
    await _refresh();
    _say(r['event'] == 'error' ? '${r['message']}' : null,
        error: r['event'] == 'error');
  }

  Future<void> _showUsage() async {
    final r = await WofuBridge.once(['usage']);
    if (!mounted) return;
    final body = r['event'] == 'done'
        ? const JsonEncoder.withIndent('  ').convert(r['usage'])
        : '${r['message']}';
    showDialog(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('用量（通过 WofuDesk）'),
        content: SelectableText(body,
            style: const TextStyle(fontFamily: 'monospace', fontSize: 12)),
        actions: [
          TextButton(
              onPressed: () => Navigator.pop(ctx), child: const Text('关闭'))
        ],
      ),
    );
  }

  void _openAssistant() {
    showDialog(
      context: context,
      barrierDismissible: false,
      builder: (_) => WofuAssistantDialog(onSignedOut: _refresh),
    );
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final dim = theme.textTheme.titleLarge?.color?.withOpacity(0.55);
    final name = (_account?['name'] as String?) ?? '';
    final busy = _login != null;

    Widget trailing;
    if (_account == null) {
      trailing = const SizedBox(
          width: 16, height: 16, child: CircularProgressIndicator(strokeWidth: 2));
    } else if (!_loggedIn) {
      trailing = busy
          ? TextButton(onPressed: () => _login?.cancel(), child: const Text('取消'))
          : ElevatedButton(
              style: ElevatedButton.styleFrom(
                backgroundColor: MyTheme.accent,
                foregroundColor: Colors.white,
                elevation: 0,
                padding: const EdgeInsets.symmetric(horizontal: 14),
                shape: RoundedRectangleBorder(
                    borderRadius: BorderRadius.circular(8)),
              ),
              onPressed: _startLogin,
              child: const Text('登录'),
            );
    } else {
      trailing = Row(mainAxisSize: MainAxisSize.min, children: [
        Tooltip(
          message: 'AI 助手',
          child: IconButton(
            icon: const Icon(Icons.auto_awesome, color: MyTheme.accent),
            onPressed: _openAssistant,
          ),
        ),
        PopupMenuButton<String>(
          tooltip: '更多',
          icon: Icon(Icons.more_horiz, color: dim),
          onSelected: (v) => v == 'usage' ? _showUsage() : _logout(),
          itemBuilder: (_) => const [
            PopupMenuItem(value: 'usage', child: Text('查看用量')),
            PopupMenuItem(value: 'logout', child: Text('退出登录')),
          ],
        ),
      ]);
    }

    final subtitle = _note ??
        (_loggedIn ? '已登录 · 可使用 AI 助手' : '登录小助手账号，使用 AI 助手');

    return Container(
      margin: const EdgeInsets.fromLTRB(20, 14, 11, 4),
      padding: const EdgeInsets.fromLTRB(12, 10, 6, 10),
      decoration: BoxDecoration(
        color: MyTheme.accent.withOpacity(0.06),
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: MyTheme.accent.withOpacity(0.16)),
      ),
      child: Row(children: [
        Container(
          width: 36,
          height: 36,
          alignment: Alignment.center,
          decoration: const BoxDecoration(
            shape: BoxShape.circle,
            gradient: LinearGradient(
              colors: [Color(0xFF14B8A6), Color(0xFF4F46E5)],
              begin: Alignment.topLeft,
              end: Alignment.bottomRight,
            ),
          ),
          child: _loggedIn && name.isNotEmpty
              ? Text(name.characters.first.toUpperCase(),
                  style: const TextStyle(
                      color: Colors.white,
                      fontWeight: FontWeight.w600,
                      fontSize: 16))
              : const Icon(Icons.person_outline, color: Colors.white, size: 20),
        ),
        const SizedBox(width: 10),
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(_loggedIn ? name : '小助手账号',
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(
                      fontSize: 14, fontWeight: FontWeight.w600)),
              const SizedBox(height: 2),
              Text(subtitle,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                      fontSize: 12,
                      color: _noteIsError ? Colors.redAccent : dim)),
            ],
          ),
        ),
        trailing,
      ]),
    );
  }
}

// ------------------------------------------------------------ AI assistant

class _Msg {
  final String role; // user | assistant | error
  String text;
  _Msg(this.role, this.text);
}

class WofuAssistantDialog extends StatefulWidget {
  final VoidCallback? onSignedOut;
  const WofuAssistantDialog({Key? key, this.onSignedOut}) : super(key: key);

  @override
  State<WofuAssistantDialog> createState() => _WofuAssistantDialogState();
}

class _WofuAssistantDialogState extends State<WofuAssistantDialog> {
  final _input = TextEditingController();
  final _scroll = ScrollController();
  final _focus = FocusNode();
  final _msgs = <_Msg>[];
  List<String> _models = [];
  String? _model;
  WofuCall? _call;

  @override
  void initState() {
    super.initState();
    _loadModels();
  }

  @override
  void dispose() {
    _call?.cancel();
    _input.dispose();
    _scroll.dispose();
    _focus.dispose();
    super.dispose();
  }

  Future<void> _loadModels() async {
    final r = await WofuBridge.once(['models']);
    if (!mounted) return;
    if (r['event'] == 'done') {
      final m = (r['models'] as List?)?.cast<String>() ?? [];
      setState(() {
        _models = m;
        _model = m.isNotEmpty ? m.first : null;
      });
    } else {
      setState(() => _msgs.add(_Msg('error', '${r['message']}')));
      if (r['kind'] == 'not_logged_in') widget.onSignedOut?.call();
    }
  }

  void _toBottom() {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (_scroll.hasClients) {
        _scroll.jumpTo(_scroll.position.maxScrollExtent);
      }
    });
  }

  Future<void> _send() async {
    final text = _input.text.trim();
    if (text.isEmpty || _call != null) return;
    _input.clear();
    setState(() => _msgs.add(_Msg('user', text)));
    // conversation history (without error bubbles), last 20 turns
    final history = _msgs
        .where((m) => m.role != 'error')
        .map((m) => {'role': m.role, 'content': m.text})
        .toList();
    final recent =
        history.length > 20 ? history.sublist(history.length - 20) : history;
    final reply = _Msg('assistant', '');
    setState(() => _msgs.add(reply));
    _toBottom();
    try {
      final call = await WofuBridge.start(['chat'],
          input: jsonEncode({'model': _model, 'messages': recent}));
      setState(() => _call = call);
      await for (final e in call.events) {
        if (e['event'] == 'delta') {
          setState(() => reply.text += '${e['text']}');
          _toBottom();
        } else if (e['event'] == 'error') {
          setState(() {
            if (reply.text.isEmpty) _msgs.remove(reply);
            if (e['kind'] != 'cancelled') {
              _msgs.add(_Msg('error', '${e['message']}'));
            }
          });
          if (e['kind'] == 'not_logged_in') widget.onSignedOut?.call();
        }
      }
    } catch (e) {
      setState(() => _msgs.add(_Msg('error', '$e')));
    } finally {
      if (mounted) {
        setState(() => _call = null);
        _focus.requestFocus();
      }
    }
  }

  Widget _bubble(_Msg m) {
    final mine = m.role == 'user';
    final err = m.role == 'error';
    final bg = err
        ? Colors.red.withOpacity(0.08)
        : mine
            ? MyTheme.accent
            : Theme.of(context).dividerColor.withOpacity(0.12);
    final fg = mine
        ? Colors.white
        : err
            ? Colors.redAccent
            : Theme.of(context).textTheme.bodyMedium?.color;
    return Align(
      alignment: mine ? Alignment.centerRight : Alignment.centerLeft,
      child: Container(
        constraints: const BoxConstraints(maxWidth: 440),
        margin: const EdgeInsets.symmetric(vertical: 4),
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
        decoration:
            BoxDecoration(color: bg, borderRadius: BorderRadius.circular(10)),
        child: m.text.isEmpty
            ? const SizedBox(
                width: 14,
                height: 14,
                child: CircularProgressIndicator(strokeWidth: 2))
            : SelectableText(m.text,
                style: TextStyle(color: fg, fontSize: 14, height: 1.45)),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final streaming = _call != null;
    return Dialog(
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
      child: SizedBox(
        width: 560,
        height: 560,
        child: Column(children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(18, 12, 8, 4),
            child: Row(children: [
              const Icon(Icons.auto_awesome, color: MyTheme.accent, size: 20),
              const SizedBox(width: 8),
              const Text('AI 助手',
                  style: TextStyle(fontSize: 16, fontWeight: FontWeight.w600)),
              const Spacer(),
              if (_models.length > 1)
                DropdownButton<String>(
                  value: _model,
                  underline: const SizedBox(),
                  style: TextStyle(
                      fontSize: 13,
                      color: Theme.of(context).textTheme.bodyMedium?.color),
                  items: _models
                      .map((m) => DropdownMenuItem(value: m, child: Text(m)))
                      .toList(),
                  onChanged: streaming ? null : (v) => setState(() => _model = v),
                )
              else if (_model != null)
                Text(_model!,
                    style: TextStyle(
                        fontSize: 13, color: Theme.of(context).hintColor)),
              IconButton(
                tooltip: '关闭',
                icon: const Icon(Icons.close, size: 20),
                onPressed: () => Navigator.pop(context),
              ),
            ]),
          ),
          const Divider(height: 1),
          Expanded(
            child: _msgs.isEmpty
                ? Center(
                    child: Text('问点什么吧，比如“远程时画面卡顿怎么办”',
                        style: TextStyle(color: Theme.of(context).hintColor)))
                : ListView.builder(
                    controller: _scroll,
                    padding: const EdgeInsets.all(14),
                    itemCount: _msgs.length,
                    itemBuilder: (_, i) => _bubble(_msgs[i]),
                  ),
          ),
          const Divider(height: 1),
          Padding(
            padding: const EdgeInsets.fromLTRB(14, 10, 10, 12),
            child: Row(children: [
              Expanded(
                child: Shortcuts(
                  shortcuts: const {
                    SingleActivator(LogicalKeyboardKey.enter): _SendIntent(),
                  },
                  child: Actions(
                    actions: {
                      _SendIntent: CallbackAction<_SendIntent>(
                          onInvoke: (_) => _send()),
                    },
                    child: TextField(
                      controller: _input,
                      focusNode: _focus,
                      autofocus: true,
                      minLines: 1,
                      maxLines: 5,
                      decoration: InputDecoration(
                        hintText: '输入问题，回车发送，Shift+回车换行',
                        isDense: true,
                        border: OutlineInputBorder(
                            borderRadius: BorderRadius.circular(10)),
                      ),
                    ),
                  ),
                ),
              ),
              const SizedBox(width: 8),
              streaming
                  ? IconButton(
                      tooltip: '停止',
                      icon: const Icon(Icons.stop_circle_outlined,
                          color: Colors.redAccent),
                      onPressed: () => _call?.cancel(),
                    )
                  : IconButton(
                      tooltip: '发送',
                      icon: const Icon(Icons.send_rounded,
                          color: MyTheme.accent),
                      onPressed: _send,
                    ),
            ]),
          ),
        ]),
      ),
    );
  }
}

class _SendIntent extends Intent {
  const _SendIntent();
}
