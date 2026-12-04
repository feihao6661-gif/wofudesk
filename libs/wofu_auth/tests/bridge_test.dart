// Exercises the WofuBridge logic from flutter/lib/desktop/widgets/wofu_account.dart
// (copied verbatim below, with the executable made configurable) against the
// real WofuDesk library through tests/dylib_harness.c.
//   dart run tests/bridge_test.dart /tmp/harness
import 'dart:async';
import 'dart:convert';
import 'dart:io';

late String exe;

// ---- begin copy (Platform.resolvedExecutable -> exe) ----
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
    final p = await Process.start(exe, ['--wofu-ui', ...args]);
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
      if (!t.startsWith('{')) return;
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

  static Future<Map<String, dynamic>> once(List<String> args) async {
    final call = await start(args);
    Map<String, dynamic> last = {'event': 'error', 'message': '无响应'};
    await for (final e in call.events) {
      last = e;
    }
    return last;
  }
}
// ---- end copy ----

var failed = 0;
void check(String name, bool ok) {
  print('  ${ok ? "✓" : "✗"} $name');
  if (!ok) failed++;
}

Future<void> main(List<String> args) async {
  exe = args[0];
  final s = await WofuBridge.once(['status']);
  check('status 已登录', s['event'] == 'done' && s['logged_in'] == true);

  final m = await WofuBridge.once(['models']);
  check('models', (m['models'] as List).contains('qwen-mock'));

  final call = await WofuBridge.start(['chat'],
      input: jsonEncode({'model': null, 'messages': [{'role': 'user', 'content': '中文流式测试'}]}));
  var text = '';
  String? model;
  var done = false;
  await for (final e in call.events) {
    if (e['event'] == 'model') model = e['model'];
    if (e['event'] == 'delta') text += e['text'];
    if (e['event'] == 'done') done = true;
  }
  check('流式拼接完整（UTF-8 不乱码）', text == '你好！你说的是：中文流式测试');
  check('未指定模型时用第一个', model == 'qwen-mock');
  check('结束事件', done);

  // cancellation: a process that never answers (sleep) is killed
  exe = '/bin/sleep';
  final slow = await Process.start('/bin/sleep', ['30']);
  slow.kill();
  final c2 = await WofuBridge.start(['30']); // runs `/bin/sleep --wofu-ui 30` -> fails fast
  final r2 = await c2.events.last;
  check('子进程异常退出时给出错误', r2['event'] == 'error' && r2['kind'] == 'other');

  exe = '/bin/cat'; // waits on stdin forever if we did not close it; we do
  final c3 = await WofuBridge.start([]);
  c3.cancel();
  final r3 = await c3.events.last.timeout(const Duration(seconds: 5));
  check('取消后得到 cancelled 事件', r3['kind'] == 'cancelled');

  print(failed == 0 ? '全部通过' : '$failed 项失败');
  exit(failed == 0 ? 0 : 1);
}
