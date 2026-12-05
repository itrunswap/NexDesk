import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/assist/connection_mode_menu.dart';
import 'package:twinsill_desktop/ui/components/nd_components.dart';
import 'package:twinsill_desktop/connection/desktop_settings.dart';
import 'package:twinsill_desktop/lan/native_collaboration.dart';
import 'package:twinsill_desktop/lan/file_panel.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/lan/session_window.dart';
import 'package:twinsill_desktop/transfer/bulk_transfer_queue.dart';
import 'package:twinsill_desktop/transfer/transfer_page.dart';
import 'package:twinsill_desktop/ui/nexdesk_theme.dart';
import 'package:twinsill_desktop/wall/synchronized_input.dart';
import 'package:twinsill_desktop/wall/wall_controller.dart';

import '../test_support/session_menu_fixture.dart';

void main() {
  test('group input uses the selected viewers and their active display generations', () {
    final sent = <(int, DesktopAction, int, int, bool)>[];
    final sync = SynchronizedInput((
      viewer,
      action, {
      generation = 0,
      x = 0,
      y = 0,
      code = 0,
      down = false,
    }) {
      sent.add((viewer, action, generation, x, down));
      return true;
    });
    bool press(int generation, Map<int, int> eligible) => sync.dispatch(
      4,
      DesktopAction.button,
      eligible: eligible,
      generation: generation,
      x: 2048,
      y: 1024,
      code: 1,
      down: true,
    );

    expect(press(9, {4: 9, 8: 17}), isTrue);
    expect(sent, [
      (4, DesktopAction.button, 9, 2048, true),
      (8, DesktopAction.button, 17, 2048, true),
    ]);

    sent.clear();
    sync.reconcile({4: 9}); // The second viewer lost its grant.
    expect(sent, [
      (4, DesktopAction.release, 0, 0, false),
      (8, DesktopAction.release, 0, 0, false),
    ]);
    sent.clear();
    expect(press(9, {4: 10}), isFalse);
    expect(sent, isEmpty);
    expect(press(10, {4: 10}), isTrue);
    sync.release(); // The surface lost focus.
    expect(sent, [
      (4, DesktopAction.button, 10, 2048, true),
      (4, DesktopAction.release, 0, 0, false),
    ]);
  });

  test('a group enqueue failure releases already pressed targets', () {
    final released = <int>[];
    final sync = SynchronizedInput((
      viewer,
      action, {
      generation = 0,
      x = 0,
      y = 0,
      code = 0,
      down = false,
    }) {
      if (action == DesktopAction.release) {
        released.add(viewer);
        return true;
      }
      return viewer != 2;
    });
    expect(
      sync.dispatch(
        1,
        DesktopAction.key,
        eligible: {1: 1, 2: 4, 3: 2},
        generation: 1,
        x: 0,
        y: 0,
        code: 0x700e0,
        down: true,
      ),
      isFalse,
    );
    expect(released, [2, 1]);
  });

  testWidgets(
    'transfer device buttons wrap with live permissions and tasks show progress, completion and failure',
    (tester) async {
      final native = MenuDesktopFixture();
      native.collaboration.grant = CollaborationCapability.fileRead.bit;
      final wall = WallController(native, onEnded: (_) {})..show(true);
      var phase = 'transferring';
      final queue = BulkTransferQueue.withTransport(
        (_, _) async => const {
          'ok': {'task': 1},
        },
        (_) => {
          'tasks': [
            {
              'id': 1,
              'phase': phase,
              'size': 100,
              'bytes': 25,
              'error': 'disconnected',
            },
          ],
        },
      );
      await tester.binding.setSurfaceSize(const Size(960, 820));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      try {
        await tester.pumpWidget(
          MaterialApp(
            theme: nexdeskTheme(Brightness.dark),
            home: Scaffold(
              body: TransferPage(wall: wall, queue: queue),
            ),
          ),
        );
        for (var id = 1; id <= 3; id++) {
          wall.add(
            SessionWindowLaunch(
              viewer: id,
              address: '192.168.0.$id',
              port: 53980,
              origin: null,
              settings: const DesktopSettings(),
              saved: false,
              displayName: '工作站 $id',
            ),
          );
          final session = wall.sessions.last;
          wall.tileVisibility(session, session, true);
          session.poll();
        }
        await tester.pump();
        Finder browse(int id) =>
            find.widgetWithText(NdButton, '浏览 工作站 $id 的文件');
        final first = tester.getRect(browse(1));
        final second = tester.getRect(browse(2));
        expect(second.top, first.top);
        expect(second.left - first.right, 8);
        await tester.binding.setSurfaceSize(const Size(300, 820));
        await tester.pump();
        expect(
          tester.getTopLeft(browse(3)).dy,
          greaterThan(tester.getTopLeft(browse(1)).dy),
        );
        await tester.binding.setSurfaceSize(const Size(960, 820));
        await tester.pump();
        await tester.tap(browse(1));
        await tester.pump();
        final browser = find.byType(FilePanel);
        expect(tester.widget<FilePanel>(browser).viewer, 1);
        expect(tester.widget<FilePanel>(browser).embedded, isTrue);
        expect(find.text('主控端'), findsOneWidget);
        expect(find.text('被控端'), findsOneWidget);

        native.collaboration.grant = 0;
        wall.sessions.first.poll();
        await tester.pump();
        expect(browse(1), findsNothing);
        expect(browse(2), findsOneWidget);
        expect(browser, findsNothing);

        const target = (viewer: 2, label: '工作站 2');
        queue.enqueue(['example.txt'], [target]);
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 301));
        final bar = tester.widget<LinearProgressIndicator>(
          find.byType(LinearProgressIndicator),
        );
        expect(bar.value, .25);
        expect(bar.minHeight, 6);
        expect(bar.borderRadius, BorderRadius.circular(NdRadius.sm));
        phase = 'complete';
        await tester.pump(const Duration(milliseconds: 301));
        final badge = find.widgetWithText(NdBadge, '已完成 · SHA-256 已校验');
        expect(tester.widget<NdBadge>(badge).tone, NdBadgeTone.green);
        phase = 'failed';
        queue.enqueue(['other.txt'], [target]);
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 301));
        final failure = find.text(
          const CollaborationIssue('disconnected').message,
        );
        final theme = Theme.of(tester.element(failure));
        expect(
          tester.widget<Text>(failure).style?.color,
          tester.element(failure).nd.dangerText,
        );
        final shape = theme.snackBarTheme.shape! as RoundedRectangleBorder;
        expect(shape.side.color, theme.colorScheme.outlineVariant);
        expect(shape.borderRadius, BorderRadius.circular(NdRadius.md));
        expect(tester.takeException(), isNull);
      } finally {
        await tester.pumpWidget(const SizedBox.shrink());
        wall.dispose();
        queue.dispose();
      }
    },
  );

  testWidgets(
    'bulk transfers use an independent task per viewer and a bounded queue',
    (tester) async {
      const file = r'C:\fixture\test.txt';
      final starts = <int>[];
      final canceled = <int>[];
      final phases = <int, String>{};
      final queue = BulkTransferQueue.withTransport(
        (viewer, request) async {
          if (request['operation'] == 'task') {
            canceled.add(viewer);
            phases[viewer] = 'canceled';
            return const {'ok': null};
          }
          expectSync(request, {'operation': 'upload_path', 'path': file});
          starts.add(viewer);
          return {
            'ok': {'task': 1},
          };
        },
        (viewer) => {
          'tasks': [
            {
              'id': 1,
              'phase': phases[viewer] ?? 'transferring',
              'bytes': 12,
              'size': 42,
            },
          ],
        },
      );
      addTearDown(queue.dispose);
      final targets = [
        for (var id = 1; id <= 5; id++) (viewer: id, label: 'Device $id'),
      ];
      queue.enqueue([file, file], targets);
      expect(queue.jobs.length, 5);
      expect(queue.jobs.first.name, 'test.txt');
      expect(starts, [1, 2, 3]);
      await tester.pump();
      phases[2] = 'complete';
      await tester.pump(const Duration(milliseconds: 301));
      expect(starts, [1, 2, 3, 4]);

      queue.cancel(queue.jobs.first);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 301));
      expect(canceled, [1]);
      expect(queue.jobs.first.phase, 'canceled');
      expect(starts, [1, 2, 3, 4, 5]);
      queue.retry(queue.jobs.first);
      expect(queue.jobs.first.phase, 'queued');
      phases[3] = phases[4] = phases[5] = 'complete';
      await tester.pump(const Duration(milliseconds: 301));
      expect(starts, [1, 2, 3, 4, 5, 1]);
      phases[1] = 'complete';
      await tester.pump(const Duration(milliseconds: 301));
      queue.clearFinished();
      expect(queue.jobs, isEmpty);
    },
  );

  testWidgets('security password dialog requires confirmation before sending', (
    tester,
  ) async {
    String? saved;
    await tester.pumpWidget(
      MaterialApp(
        home: Builder(
          builder: (context) => TextButton(
            onPressed: () => showDialog<void>(
              context: context,
              builder: (_) => SecurityPasswordDialog(
                directory: true,
                onSave: (password) async {
                  saved = password;
                  return null;
                },
              ),
            ),
            child: const Text('配置'),
          ),
        ),
      ),
    );
    await tester.tap(find.text('配置'));
    await tester.pumpAndSettle();
    final fields = find.byType(TextField);
    expect(fields, findsNWidgets(2));
    await tester.enterText(fields.first, 'Fixture!9');
    await tester.enterText(fields.last, 'Mismatch');
    await tester.pump();
    final save = find.widgetWithText(NdButton, '保存');
    expect(tester.widget<NdButton>(save).onPressed, isNull);
    await tester.enterText(fields.last, 'Fixture!9');
    await tester.pump();
    await tester.tap(save);
    await tester.pumpAndSettle();
    expect(saved, 'Fixture!9');
    expect(fields, findsNothing);
  });
}
