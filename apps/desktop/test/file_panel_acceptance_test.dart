import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/lan/file_panel.dart';
import 'package:twinsill_desktop/lan/native_collaboration.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/preview/native_preview.dart';

void main() {
  const library = String.fromEnvironment('NEXDESK_CORE_LIBRARY');
  final agent = Platform.environment['NEXDESK_FILE_PANEL_TEST_AGENT'];
  final data = Platform.environment['NEXDESK_DATA_DIR'];

  testWidgets(
    'dragging a file to the remote folder previews and transfers it',
    (tester) async {
      const contents = 'NexDesk 双栏拖放验收';
      const filename = '传输样本.txt';
      final preview = NativePreview.tryLoad()!;
      final desktop = NativeDesktop.tryLoad(preview)!;
      final collaboration = desktop.collaboration!;
      final capabilities =
          CollaborationCapability.fileRead.bit |
          CollaborationCapability.fileWrite.bit;
      const textureChannel = MethodChannel('dev.nexdesk/m1_texture');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(textureChannel, (_) async => null);
      addTearDown(
        () => messenger.setMockMethodCallHandler(textureChannel, null),
      );
      final parent = Directory(data!).resolveSymbolicLinksSync();
      final root = Directory(parent).createTempSync('file-panel-');
      expect(root.parent.resolveSymbolicLinksSync(), parent);
      final local = Directory('${root.path}/local')..createSync();
      final remote = Directory('${root.path}/remote/收件箱')
        ..createSync(recursive: true);
      File('${local.path}/$filename').writeAsStringSync(contents);

      int? viewer;
      Process? host;
      StreamIterator<String>? hostEvents;
      try {
        await tester.runAsync(() async {
          final process = await Process.start(
            agent!,
            [
              'host',
              '--listen',
              '127.0.0.1:0',
              '--volatile',
              '--share-root',
              remote.parent.path,
            ],
            environment: {'NEXDESK_DATA_DIR': '${root.path}/host'},
          );
          host = process;
          unawaited(process.stderr.drain<void>());
          final events = StreamIterator<String>(
            process.stdout
                .transform(utf8.decoder)
                .transform(const LineSplitter())
                .where((line) => line.startsWith('{')),
          );
          hostEvents = events;
          Future<Map<String, Object?>> event(String kind) async {
            while (await events.moveNext().timeout(
              const Duration(seconds: 8),
            )) {
              final current = (jsonDecode(events.current) as Map)
                  .cast<String, Object?>();
              if (current['event'] == kind) return current;
            }
            throw StateError('Missing host event $kind');
          }

          final ready = await event('ready');
          final id = desktop.connect(
            '127.0.0.1',
            ready['port'] as int,
            ready['code'] as String,
            control: false,
            remember: false,
            stored: false,
            capabilities: capabilities,
          );
          expect(id, greaterThan(0));
          viewer = id;
          await _waitFor(() => preview.inspect(id).status == 12);
          expect(desktop.inspect(id).identity, ready['identity']);
          expect(desktop.trust(id), isTrue);
          final request = await event('request');
          process.stdin.writeln(
            jsonEncode({
              'command': 'decide',
              'request': request['request'],
              'decision': 'view',
              'capabilities': capabilities,
            }),
          );
          await process.stdin.flush();
          await event('active');
          await _waitFor(() => preview.inspect(id).status == 2);
          if (Platform.environment['NEXDESK_REQUIRE_NATIVE_TEST'] == '1') {
            expect(desktop.inspect(id).transportEngine, 'native-udp-v1');
          }
        });
        await tester.binding.setSurfaceSize(const Size(1120, 800));
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: FilePanel(
                native: collaboration,
                viewer: viewer!,
                capabilities: capabilities,
                initialDirectory: local.path,
              ),
            ),
          ),
        );
        final inbox = find.text('收件箱');
        await _waitForWidget(tester, inbox);
        await tester.tap(inbox);
        await _waitForWidget(tester, find.text('/收件箱'));
        final source = find.text(filename);
        await _waitForWidget(tester, source);
        final destination = tester.getCenter(find.text('被控端'));
        final origin = tester.getCenter(source);
        await tester.dragFrom(origin, destination - origin);
        await tester.pumpAndSettle();
        expect(find.text('上传到被控端'), findsOneWidget);
        expect(find.textContaining('目标目录  /收件箱'), findsOneWidget);
        await tester.tap(find.text('开始传输'));
        await _waitForWidget(tester, find.textContaining('已完成'));
        expect(File('${remote.path}/$filename').readAsStringSync(), contents);
        await tester.runAsync(() async {
          final picked = File('${root.path}/bulk-selected.txt');
          await picked.writeAsString(contents);
          final response = await collaboration.request(viewer!, {
            'operation': 'upload_path',
            'path': picked.path,
          });
          final task = (response['ok'] as Map)['task'];
          await _waitFor(() {
            final info = collaboration.inspect(viewer!);
            final tasks = (info['tasks'] as List).cast<Map>();
            return tasks.any(
              (item) => item['id'] == task && item['phase'] == 'complete',
            );
          });
          expect(
            File('${remote.parent.path}/bulk-selected.txt').readAsStringSync(),
            contents,
          );
          expect(collaboration.inspect(viewer!)['local_root'], local.path);
        });
      } finally {
        await tester.pumpWidget(const SizedBox.shrink());
        await tester.binding.setSurfaceSize(null);
        await tester.runAsync(() async {
          if (viewer case final id?) await preview.stop(id);
          if (host case final process?) {
            try {
              await process.stdin.close().timeout(const Duration(seconds: 2));
              await process.exitCode.timeout(const Duration(seconds: 5));
            } on TimeoutException {
              process.kill();
              await process.exitCode;
            }
          }
          await hostEvents?.cancel();
          // The controller can still hold the directory while the native task exits.
          for (var attempt = 0; ; attempt++) {
            try {
              root.deleteSync(recursive: true);
              break;
            } on PathAccessException {
              if (attempt == 20) rethrow;
              await Future<void>.delayed(const Duration(milliseconds: 50));
            }
          }
        });
      }
    },
    skip: library.isEmpty || agent == null || data == null,
  );
}

Future<void> _waitFor(bool Function() ready) async {
  final timer = Stopwatch()..start();
  while (!ready() && timer.elapsed < const Duration(seconds: 8)) {
    await Future<void>.delayed(const Duration(milliseconds: 30));
  }
  expect(ready(), isTrue);
}

Future<void> _waitForWidget(WidgetTester tester, Finder finder) async {
  final timer = Stopwatch()..start();
  while (finder.evaluate().isEmpty &&
      timer.elapsed < const Duration(seconds: 8)) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 25)),
    );
    await tester.pump(const Duration(milliseconds: 50));
  }
  expect(finder, findsOneWidget);
}
