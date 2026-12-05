import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/connection/desktop_settings.dart';
import 'package:twinsill_desktop/ui/components/nd_components.dart';
import 'package:twinsill_desktop/connection/target_validator.dart';
import 'package:twinsill_desktop/connection/video_quality.dart';
import 'package:twinsill_desktop/lan/media_diagnostics.dart';
import 'package:twinsill_desktop/lan/native_collaboration.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/lan/remote_surface.dart';
import 'package:twinsill_desktop/lan/session_screen.dart';
import 'package:twinsill_desktop/lan/session_status.dart';
import 'package:twinsill_desktop/lan/session_window.dart';
import 'package:twinsill_desktop/main.dart';
import 'package:twinsill_desktop/preview/native_preview.dart';
import 'package:twinsill_desktop/ui/nexdesk_theme.dart';
import 'package:twinsill_desktop/session/cascading_menu.dart';
import 'package:twinsill_desktop/session/session_display_menu.dart';
import 'package:twinsill_desktop/settings/workspace_preferences.dart';

import '../test_support/session_menu_fixture.dart';

import 'package:twinsill_desktop/wall/focus_session_view.dart';
import 'package:twinsill_desktop/wall/wall_controller.dart';
import 'package:twinsill_desktop/wall/wall_session.dart';

void main() {
  testWidgets(
    'independent window retries transient defaults and releases control while video recovers',
    (tester) async {
      final native = MenuDesktopFixture(control: true);
      native.collaboration.qualityErrors.add('timeout');
      await tester.pumpWidget(
        MaterialApp(
          home: LanSessionScreen(native: native, launch: _launch(1)),
        ),
      );
      await tester.pump(const Duration(milliseconds: 110));
      expect(native.collaboration.qualityCalls, 1);
      await tester.pump(const Duration(milliseconds: 600));
      expect(native.collaboration.qualityCalls, 1);
      await tester.pump(const Duration(seconds: 1));
      await tester.pump(const Duration(milliseconds: 110));
      expect(native.collaboration.qualityCalls, 2);
      expect(
        tester.widget<RemoteSurface>(find.byType(RemoteSurface)).canInput,
        isTrue,
      );
      native.info = const DesktopInfo(
        generation: 1,
        canInput: true,
        mediaInterrupted: true,
      );
      await tester.pump(const Duration(milliseconds: 110));
      expect(find.text(mediaRecoveryNotice), findsOneWidget);
      expect(
        tester.widget<RemoteSurface>(find.byType(RemoteSurface)).canInput,
        isFalse,
      );
      native.info = const DesktopInfo(generation: 2, canInput: true);
      await tester.pump(const Duration(milliseconds: 110));
      expect(find.text(mediaRecoveryNotice), findsNothing);
      expect(
        tester.widget<RemoteSurface>(find.byType(RemoteSurface)).canInput,
        isTrue,
      );

      native.preview.state = const PreviewState(status: 11);
      await tester.pump(const Duration(milliseconds: 110));
      native.collaboration.qualityErrors.add('denied');
      native.preview.state = const PreviewState(
        status: 2,
        width: 1920,
        height: 1080,
      );
      await tester.pump(const Duration(milliseconds: 110));
      await tester.pump(const Duration(seconds: 10));
      expect(native.collaboration.qualityCalls, 3);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  test('distinguishes ICE candidate protocol and each local TURN hop', () {
    expect(turnTransport({'protocol': 'udp', 'relay_protocol': 'tcp'}), 'TCP');
    expect(turnTransport({'protocol': 'udp', 'relay_protocol': 'udp'}), 'UDP');
    expect(turnTransport({'protocol': 'udp', 'relay_protocol': 'tls'}), 'TLS');
    expect(turnTransport({'protocol': 'udp', 'local_relay': false}), '此端直连');
    expect(turnTransport({'protocol': 'udp'}), '未上报');
    expect(turnTransport(null), '未上报');
  });

  testWidgets(
    'feedback retains one bounded anonymous report after disconnect',
    (tester) async {
      final native = MenuDesktopFixture();
      final wall = WallController(native, onEnded: (_) {});
      try {
        native.collaboration.mediaSample = {
          'local_root': 'private-example',
          'decoded_frame': {
            'width': 1280,
            'height': 720,
            'private': 'private-example',
          },
          'session': {
            'frames_per_second': 29.5,
            'kilobits_per_second': double.nan,
            'media': {
              'ice': {
                'relayed': true,
                'relay_protocol': 'tcp',
                'address': 'private-example',
                'rtt_ms': 15,
              },
            },
            'recovery': [
              for (var i = 0; i < 40; i++)
                {
                  'stage': 'media_resumed',
                  'at_ms': i,
                  'identity': 'private-example',
                },
              {'stage': 'private-example', 'at_ms': 40},
            ],
          },
        };
        wall.add(_launch(1));
        final active = wall.mediaReports().single.toJson();
        expect(active['ended'], false);
        expect(active['decode_fps'], 29.5);
        expect(active['local_turn'], 'tcp');
        expect(active['decoded_frame'], {'width': 1280, 'height': 720});
        expect(active.containsKey('receive_kbps'), false);
        expect((active['events'] as List).first, {
          'stage': 'media_resumed',
          'at_ms': 9,
        });
        expect(active.toString(), isNot(contains('private-example')));
        await wall.disconnect(wall.sessions.single);
        expect(wall.mediaReports().single.toJson(), {...active, 'ended': true});
        native.collaboration.mediaSample = {
          'session': {
            'recovery': [
              {'stage': 'first_frame', 'at_ms': 600},
            ],
          },
        };
        wall.add(_launch(2));
        expect(wall.mediaReports().length, 2);
        await wall.disconnect(wall.sessions.single);
        expect(wall.mediaReports().single.toJson()['events'], [
          {'stage': 'first_frame', 'at_ms': 600},
        ]);
      } finally {
        wall.dispose();
      }
    },
  );

  testWidgets(
    'transport cap works for view-only sessions and displays measured pixels',
    (tester) async {
      final native = MenuDesktopFixture();
      final wall = WallController(native, onEnded: (_) {});
      try {
        final session = await _focusWall(tester, wall);
        session.grant = 0;
        expect(native.collaboration.calls, isNot(contains('diagnostics')));
        await _tap(tester, '显示');
        expect(
          tester
              .widget<NdMenuItem>(find.widgetWithText(NdMenuItem, '连接与媒体统计'))
              .hint,
          contains('实收 1920×1080'),
        );
        await _tap(tester, '画质调整');
        for (final label in ['流畅', '高清', '超清', '原画', '自动']) {
          expect(find.widgetWithText(NdMenuItem, label), findsOneWidget);
        }
        await _tap(tester, '超清');
        expect(session.appliedQuality?.resolution, StreamResolution.qhd);
        expect(session.appliedQuality?.maxMbps, 24);
        expect(native.collaboration.calls, isNot(contains('apply')));
        expect(native.collaboration.calls, isNot(contains('diagnostics')));
      } finally {
        await tester.pumpWidget(const SizedBox.shrink());
        wall.dispose();
      }
    },
  );
  test(
    'all display presets match workspace defaults and preserve the chosen fps',
    () {
      const expected = [
        (VideoProfile.auto, StreamResolution.native, null),
        (VideoProfile.smooth, StreamResolution.fullHd, 6),
        (VideoProfile.auto, StreamResolution.fullHd, 12),
        (VideoProfile.clear, StreamResolution.qhd, 24),
        (VideoProfile.clear, StreamResolution.native, 48),
      ];
      for (final p in SessionQualityPreset.values) {
        final quality = WorkspacePreferences.fromJson({
          'quality': p.index,
          'fps': 144,
        }).videoQuality(const VideoQuality());
        expect((
          quality.profile,
          quality.resolution,
          quality.maxMbps,
        ), expected[p.index]);
        expect(quality.fps, 144);
        expect(SessionQualityPreset.of(quality), p);
        for (final cap in [null, 1, 5, 80]) {
          expect(
            SessionQualityPreset.of(quality.withMaxMbps(cap)),
            cap == p.mbps ? p : null,
          );
        }
        expect(
          SessionQualityPreset.of(
            quality.withCaps(fixedFps: true, lowLatency: true),
          ),
          p,
        );
      }
      expect(
        SessionQualityPreset.of(
          const VideoQuality(profile: VideoProfile.smooth, maxMbps: 5),
        ),
        isNull,
      );
    },
  );

  test(
    'video quality only writes enabled flags and reads previous presets',
    () {
      const legacy = <String, Object?>{'preset': 'auto', 'fps': 30};
      final previous = VideoQuality.fromJson(legacy);
      expect(previous.isDefault, isTrue);
      expect(previous.toJson(), legacy);
      final quality = WorkspacePreferences.fromJson({
        'fixed_fps': true,
        'low_latency': true,
        'quality': SessionQualityPreset.original.index,
      }).videoQuality(previous);
      expect(quality.isDefault, isFalse);
      expect(quality.toJson(), {
        'preset': 'clear',
        'fps': 30,
        'max_mbps': 48,
        'fixed_fps': true,
        'low_latency': true,
      });
      expect(VideoQuality.fromJson(quality.toJson()).matches(quality), isTrue);
    },
  );

  testWidgets(
    'still status refreshes even when local preferences return null',
    (tester) async {
      final native = MenuDesktopFixture();
      final session = _session(native);
      const channel = MethodChannel('dev.nexdesk/session_window');
      final messenger = tester.binding.defaultBinaryMessenger;
      final prefs = Completer<Object?>();
      messenger.setMockMethodCallHandler(channel, (_) => prefs.future);
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      try {
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: SessionDisplayMenu(
                session: session,
                modes: session.displayModes,
                onOpenChanged: (_) {},
                layout: (_, actions, _) => Row(children: actions),
              ),
            ),
          ),
        );
        for (final enabled in [true, false, null]) {
          native.collaboration.mediaSample = {
            'session': {
              'media': {'still_rgb': enabled},
            },
          };
          await _tap(tester, '显示');
          await _tap(tester, '高级设置');
          final label = switch (enabled) {
            true => '自动',
            false => '对端未启用',
            null => '等待统计',
          };
          expect(find.text('静帧无损 · $label'), findsOneWidget);
          if (!prefs.isCompleted) prefs.complete(null);
          await _tap(tester, '显示');
        }
      } finally {
        await tester.pumpWidget(const SizedBox.shrink());
        session.dispose();
      }
    },
  );

  testWidgets(
    'focus view applies fixed FPS only after ACK and preserves it across presets',
    (tester) async {
      final native = MenuDesktopFixture();
      final wall = WallController(native, onEnded: (_) {});
      try {
        final session = await _focusWall(tester, wall);
        await _tap(tester, '显示');
        await _tap(tester, '高级设置');
        final fixed = find.widgetWithText(NdMenuItem, '固定帧率');
        final pending = native.collaboration.pendingQuality = Completer();
        await _tap(tester, '固定帧率');
        expect(native.collaboration.qualities.last.fixedFps, isTrue);
        expect(tester.widget<NdMenuItem>(fixed).toggle, isFalse);
        expect(session.appliedQuality?.fixedFps, isNot(true));
        pending.complete(native.collaboration.qualities.last);
        await tester.pumpAndSettle();
        expect(tester.widget<NdMenuItem>(fixed).toggle, isTrue);
        expect(session.appliedQuality?.fixedFps, isTrue);
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await tester.pumpAndSettle();
        expect(find.text('固定帧率'), findsNothing);
        await _tap(tester, '画质调整');
        await _tap(tester, '超清', option: true);
        final ultra = session.appliedQuality!;
        expect(SessionQualityPreset.of(ultra), SessionQualityPreset.ultra);
        expect(ultra.fixedFps, isTrue);
        await _tap(tester, '显示');
        await _tap(tester, '媒体状态条');
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await tester.pumpAndSettle();
        expect(find.text('1920×1080 · 等待连接统计'), findsOneWidget);
        expect(native.collaboration.calls, isNot(contains('diagnostics')));
      } finally {
        await tester.pumpWidget(const SizedBox.shrink());
        wall.dispose();
      }
    },
  );

  testWidgets(
    'focus cascade applies fps and bandwidth and rolls back a physical trial on leaving',
    (tester) async {
      final native = MenuDesktopFixture();
      final wall = WallController(native, onEnded: (_) {});
      try {
        final session = await _focusWall(tester, wall);
        await _tap(tester, '显示');
        await _tap(tester, '画面刷新率');
        expect(
          tester
              .widget<NdMenuItem>(
                find.widgetWithText(NdMenuItem, '360Hz · 上限 240Hz'),
              )
              .onPressed,
          isNull,
        );
        await _tap(tester, '144Hz');
        expect(session.appliedQuality?.fps, 144);
        await _tap(tester, '显示');
        await _tap(tester, '高级设置');
        await _tap(tester, '带宽限制');
        await _tap(tester, '5 Mbps');
        expect(session.appliedQuality?.maxMbps, 5);
        await _tap(tester, '显示');
        expect(
          find.descendant(
            of: find.byWidgetPredicate(
              (w) => w is NdSubmenu && w.label == '画质调整',
            ),
            matching: find.text('自定义'),
          ),
          findsOneWidget,
        );
        await _tap(tester, '画质调整');
        expect(
          tester
              .widget<NdMenuItem>(find.widgetWithText(NdMenuItem, '自定义'))
              .selected,
          isTrue,
        );
        expect(
          tester
              .widget<NdMenuItem>(find.widgetWithText(NdMenuItem, '自动'))
              .selected,
          isFalse,
        );
        await _tap(tester, '高级设置');
        await _tap(tester, '带宽限制');
        await _tap(tester, '按画质自动', option: true);
        expect(session.appliedQuality?.maxMbps, isNull);
        await _openResolution(tester);
        await _tap(tester, '屏幕分辨率');
        expect(find.text('1920 × 1080'), findsOneWidget);
        expect(find.text('1280 × 720'), findsOneWidget);
        expect(
          tester.getTopLeft(find.text('1920 × 1080')).dy,
          lessThan(tester.getTopLeft(find.text('1280 × 720')).dy),
        );
        await _tap(tester, '1920 × 1080');
        expect(session.displayModes.preview?.mode, fastMode);
        expect(find.textContaining('秒后恢复'), findsOneWidget);
        expect(
          tester
              .widget<NdButton>(find.widgetWithText(NdButton, '保留'))
              .onPressed,
          isNull,
        );
        await _tap(tester, '返回');
        expect(native.collaboration.rolledBack, [17]);
      } finally {
        await tester.pumpWidget(const SizedBox.shrink());
        wall.dispose();
      }
    },
  );

  testWidgets(
    'focus monitor button matches the toolbar and preserves display selection and input release',
    (tester) async {
      final native = MenuDesktopFixture(control: true);
      final wall = WallController(native, onEnded: (_) {});
      try {
        final session = await _focusWall(tester, wall);
        final switcher = find.byTooltip('切换显示器');
        expect(tester.getSize(switcher), Size.square(NdButtonSize.sm.height));
        expect(
          tester.getSize(switcher),
          tester.getSize(find.byTooltip('更多工具')),
        );
        await tester.tap(switcher);
        await tester.pumpAndSettle();
        expect(
          tester.widget<RemoteSurface>(find.byType(RemoteSurface)).canInput,
          isFalse,
        );
        expect(
          find.descendant(
            of: find.widgetWithText(NdMenuItem, '显示器 1'),
            matching: find.byIcon(Icons.check),
          ),
          findsOneWidget,
        );
        await _tap(tester, '显示器 2');
        expect(
          native.actions
              .where((a) => a.action == DesktopAction.select)
              .single
              .display,
          'second',
        );
        expect(find.text('显示器 2'), findsNothing);
        native.info = const DesktopInfo(
          canInput: true,
          generation: 2,
          selected: 'second',
          displays: [DisplayChoice('second', '显示器 2')],
        );
        session.poll();
        await tester.pumpAndSettle();
        expect(
          tester
              .widget<NdIconButton>(
                find.byWidgetPredicate(
                  (widget) =>
                      widget is NdIconButton && widget.tooltip == '切换显示器',
                ),
              )
              .onPressed,
          isNull,
        );
      } finally {
        await tester.pumpWidget(const SizedBox.shrink());
        wall.dispose();
      }
    },
  );

  testWidgets(
    'a resolution trial expires at 15 seconds and needs a new capture generation to confirm',
    (tester) async {
      final native = MenuDesktopFixture();
      final session = _session(native);
      final modes = session.displayModes;
      try {
        await modes.load();
        expect(modes.exact(1920, 1080), fastMode);
        expect(modes.nearest(const Size(1920, 1080)), fastMode);
        await modes.apply(fastMode);
        expect(modes.preview?.mode, fastMode);
        expect(modes.canConfirm, isFalse);
        await modes.finish(confirm: true);
        expect(native.collaboration.calls, ['modes', 'apply']);
        session.info = const DesktopInfo(
          selected: 'first',
          generation: 2,
          sourceWidth: 1920,
          sourceHeight: 1080,
        );
        expect(modes.canConfirm, isTrue);
        await tester.pump(const Duration(seconds: 14));
        expect(modes.preview, isNotNull);
        await tester.pump(const Duration(seconds: 1));
        expect(modes.preview, isNull);
        expect(modes.canConfirm, isFalse);
        expect(modes.current, slowMode);
        expect(native.collaboration.calls, ['modes', 'apply', 'modes']);
      } finally {
        session.dispose();
      }
    },
  );

  for (final confirmed in [false, true]) {
    testWidgets(
      'leaving during a pending confirmation cancels the countdown (acknowledged: $confirmed)',
      (tester) async {
        final native = MenuDesktopFixture();
        final session = _session(native);
        final modes = session.displayModes;
        try {
          await modes.load();
          await modes.apply(fastMode);
          session.info = const DesktopInfo(
            selected: 'first',
            generation: 2,
            sourceWidth: 1920,
            sourceHeight: 1080,
          );
          native.collaboration.pendingConfirm = Completer();
          final finish = modes.finish(confirm: true);
          expect(modes.busy, isTrue);
          modes.leaveView();
          expect(modes.preview, isNull);
          expect(modes.seconds, 0);
          if (confirmed) {
            native.collaboration.pendingConfirm!.complete(const {'ok': {}});
          } else {
            native.collaboration.pendingConfirm!.completeError(
              const CollaborationIssue('timeout'),
            );
          }
          await finish;
          await tester.pump(const Duration(seconds: 20));
          expect(native.collaboration.calls, [
            'modes',
            'apply',
            'confirm',
            if (!confirmed) 'rollback',
          ]);
          expect(modes.busy, isFalse);
          expect(modes.issue, isNull);
          // A new focus view may request fresh host state.
          await modes.load();
          expect(native.collaboration.calls.last, 'modes');
        } finally {
          session.dispose();
        }
      },
    );
  }

  testWidgets(
    'leaving while apply is in flight rolls back precisely the eventual token',
    (tester) async {
      final native = MenuDesktopFixture();
      final session = _session(native);
      final modes = session.displayModes;
      try {
        await modes.load();
        native.collaboration.pendingApply = Completer();
        final applying = modes.apply(fastMode);
        modes.leaveView();
        native.collaboration.pendingApply!.complete(modePreviewReply);
        await applying;
        expect(modes.preview, isNull);
        expect(native.collaboration.calls, ['modes', 'apply', 'rollback']);
        expect(native.collaboration.rolledBack, [17]);
      } finally {
        session.dispose();
      }
    },
  );

  testWidgets(
    'reopening waits for the old rollback and a confirmed mode keeps its preset',
    (tester) async {
      final native = MenuDesktopFixture();
      final session = _session(native);
      final modes = session.displayModes;
      try {
        await modes.load();
        await modes.apply(fastMode);
        final rollback = native.collaboration.pendingRollback = Completer();
        modes.leaveView();
        expect(modes.preview, isNull);
        await modes.load();
        expect(native.collaboration.calls, ['modes', 'apply', 'rollback']);
        rollback.complete(const {'ok': {}});
        await tester.pump();
        await modes.load();
        await modes.apply(fastMode, keepAsPreset: true);
        session.info = const DesktopInfo(
          selected: 'first',
          generation: 2,
          sourceWidth: 1920,
          sourceHeight: 1080,
        );
        await modes.finish(confirm: true);
        expect(native.collaboration.remembered, isTrue);
        expect(modes.current, fastMode);
        expect(modes.preview, isNull);
        await tester.pump(const Duration(seconds: 16));
        expect(native.collaboration.calls, [
          'modes',
          'apply',
          'rollback',
          'modes',
          'apply',
          'confirm',
        ]);
      } finally {
        session.dispose();
      }
    },
  );

  testWidgets(
    'read-only focus handles shortcuts before clicking and never forwards typing',
    (tester) async {
      final native = MenuDesktopFixture();
      final wall = WallController(native, onEnded: (_) {});
      try {
        final session = await _focusWall(tester, wall);
        expect(session.canControl, isFalse);
        expect(
          tester
              .widget<RemoteSurface>(find.byType(RemoteSurface))
              .focus
              .hasFocus,
          isTrue,
        );
        await tester.sendKeyEvent(LogicalKeyboardKey.keyA);
        await _chord(tester, LogicalKeyboardKey.end);
        await _chord(tester, LogicalKeyboardKey.keyM);
        final selection = native.actions
            .where((entry) => entry.action == DesktopAction.select)
            .single;
        expect(selection.display, 'second');
        expect(selection.generation, 1);
        await _chord(tester, LogicalKeyboardKey.keyF);
        expect(native.preview.fullscreen, [true]);
        expect(
          native.actions.where((entry) => entry.action == DesktopAction.key),
          isEmpty,
        );
        await _chord(tester, LogicalKeyboardKey.keyW);
        expect(wall.focused, isNull);
        expect(native.preview.fullscreen, [true, false]);
      } finally {
        await tester.pumpWidget(const SizedBox.shrink());
        wall.dispose();
      }
    },
  );

  testWidgets(
    'returning to the wall releases held input on every synchronized viewer',
    (tester) async {
      final native = MenuDesktopFixture(control: true);
      final wall = WallController(native, onEnded: (_) {});
      try {
        await _focusWall(tester, wall);
        final first = wall.focused!;
        wall.add(_launch(2));
        final second = wall.sessions.last;
        wall.tileVisibility(second, Object(), true);
        wall.setSyncTarget(second, true);
        wall.setSyncEnabled(true);
        wall.focus(first);
        await tester.pump();
        native.actions.clear();
        await tester.sendKeyDownEvent(LogicalKeyboardKey.keyA);
        expect(
          native.actions
              .where((e) => e.action == DesktopAction.key && e.down)
              .map((e) => e.viewer),
          [1, 2],
        );
        await _chord(tester, LogicalKeyboardKey.keyW);
        expect(wall.focused, isNull);
        final released = native.actions
            .where((e) => e.action == DesktopAction.release)
            .map((e) => e.viewer);
        expect(released, containsAll([1, 2]));
        final count = native.actions.length;
        await tester.sendKeyUpEvent(LogicalKeyboardKey.keyA);
        expect(native.actions.length, count);
      } finally {
        await tester.pumpWidget(const SizedBox.shrink());
        wall.dispose();
      }
    },
  );

  testWidgets(
    'status disappears, tools update live and fit and follow indicate actual state',
    (tester) async {
      final native = MenuDesktopFixture(control: true);
      native.collaboration.grant |= CollaborationCapability.text.bit;
      final wall = WallController(native, onEnded: (_) {});
      try {
        final session = await _focusWall(tester, wall);
        final status = find.textContaining('可控制 · 1920');
        expect(status, findsOneWidget);
        await tester.pump(const Duration(seconds: 3));
        expect(status, findsNothing);
        await tester.tap(find.byTooltip('更多工具'));
        await tester.pumpAndSettle();
        final sendText = find.widgetWithText(NdMenuItem, '发送文本');
        expect(tester.widget<NdMenuItem>(sendText).onPressed, isNotNull);
        expect(find.byType(NdModal), findsNothing);
        await _chord(tester, LogicalKeyboardKey.keyW);
        expect(wall.focused, same(session));
        expect(
          native.actions.where((e) => e.action == DesktopAction.key),
          isEmpty,
        );
        session.toggleControl();
        await tester.pump();
        expect(tester.widget<NdMenuItem>(sendText).onPressed, isNull);
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await tester.pumpAndSettle();
        await _openResolution(tester);
        await _tap(tester, '画面窗口适配');
        expect(
          tester
              .widget<NdMenuItem>(
                find.byWidgetPredicate(
                  (w) => w is NdMenuItem && w.label == '自动适应窗口',
                ),
              )
              .selected,
          true,
        );
        await _tap(tester, '1:1 原始像素');
        expect(
          tester.widget<RemoteSurface>(find.byType(RemoteSurface)).scale,
          SurfaceScale.original,
        );
        await session.changeQuality(session.preferredQuality.withCaps(fps: 0));
        await tester.pump();
        await _tap(tester, '显示');
        await _tap(tester, '画面刷新率');
        expect(
          tester
              .widget<NdMenuItem>(
                find.byWidgetPredicate(
                  (w) => w is NdMenuItem && w.label == '自动',
                ),
              )
              .selected,
          true,
        );
        expect(find.text('0 FPS'), findsNothing);
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await tester.pumpAndSettle();
        expect(find.text('画质调整'), findsOneWidget);
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await tester.pumpAndSettle();
        expect(find.text('画质调整'), findsNothing);
      } finally {
        await tester.pumpWidget(const SizedBox.shrink());
        wall.dispose();
      }
    },
  );

  testWidgets(
    'live metrics keep the toolbar fixed and display panels fit their content',
    (tester) async {
      final native = MenuDesktopFixture(control: true);
      DesktopInfo metrics(double fps, double rtt) => DesktopInfo(
        canInput: true,
        selected: 'first',
        generation: 1,
        sourceWidth: 1920,
        sourceHeight: 1080,
        displays: const [DisplayChoice('first', '显示器 1')],
        decodeFps: fps,
        rttMs: rtt,
        renderBackend: 'gpu_native',
      );
      native.info = metrics(10, 25);
      final wall = WallController(native, onEnded: (_) {});
      try {
        final session = await _focusWall(tester, wall);
        final trigger = find.byKey(const ValueKey('session-display-trigger'));
        final status = find.byKey(const ValueKey('session-media-button'));
        final more = find.byTooltip('更多工具');
        final before = [
          for (final button in [trigger, status, more]) tester.getRect(button),
        ];
        expect(find.text('10 fps · 25 ms'), findsOneWidget);
        expect(before[1].width, 122);
        native.info = metrics(120, 225);
        session.poll();
        await tester.pumpAndSettle();
        expect(find.text('120 fps · 225 ms'), findsOneWidget);
        expect([
          for (final button in [trigger, status, more]) tester.getRect(button),
        ], before);

        await tester.tap(status);
        await tester.pumpAndSettle();
        expect(find.widgetWithText(NdModal, '连接与媒体统计'), findsOneWidget);
        await _tap(tester, '关闭');

        final panels = find.byKey(const ValueKey('nd-menu-panel'));
        Rect panel(double width) => [
          for (var i = 0; i < panels.evaluate().length; i++)
            tester.getRect(panels.at(i)),
        ].singleWhere((rect) => rect.width == width);
        await _openResolution(tester);
        final root = panel(272);
        for (final (label, width) in [
          ('画质调整', 168.0),
          ('高级设置', 280.0),
          ('屏幕分辨率', 300.0),
        ]) {
          await _tap(tester, label);
          final child = panel(width);
          expect(child.left, root.right + 6);
          expect(child.right, lessThanOrEqualTo(1242));
          expect(child.bottom, lessThanOrEqualTo(812));
          expect(child.overlaps(root), isFalse);
          if (label == '高级设置') {
            final slider = find.byType(NdSlider);
            expect(slider.hitTestable(), findsOneWidget);
            final toggle = find.descendant(
              of: find.widgetWithText(NdMenuItem, '固定帧率'),
              matching: find.byType(NdSwitch),
            );
            expect(tester.getRect(toggle).right, lessThan(child.right));
            expect(tester.getSize(toggle).width, 32);
          }
          await tester.sendKeyEvent(LogicalKeyboardKey.escape);
          await tester.pumpAndSettle();
        }
        await _tap(tester, '画面窗口适配');
        await _tap(tester, '1:1 原始像素');
        expect(session.scale, SurfaceScale.original);
        expect(tester.takeException(), isNull);
      } finally {
        await tester.pumpWidget(const SizedBox.shrink());
        wall.dispose();
      }
    },
  );

  testWidgets(
    'transient quality errors retry while visible and permanent rejection stays idle',
    (tester) async {
      final native = MenuDesktopFixture();
      final session = _session(native);
      try {
        native.collaboration.qualityErrors.add('timeout');
        session.present(WallPresentation.full);
        await tester.pump();
        expect(native.collaboration.qualityCalls, 1);
        await tester.pump(const Duration(milliseconds: 999));
        expect(native.collaboration.qualityCalls, 1);
        await tester.pump(const Duration(milliseconds: 1));
        expect(native.collaboration.qualityCalls, 2);
        expect(session.appliedQuality, isNotNull);
        native.collaboration.qualityErrors.add('busy');
        session.present(WallPresentation.thumbnail);
        await tester.pump();
        session.present(WallPresentation.hidden);
        await tester.pump(const Duration(seconds: 30));
        expect(native.collaboration.qualityCalls, 3);
        native.collaboration.qualityErrors.add('denied');
        session.present(WallPresentation.thumbnail);
        await tester.pump(const Duration(seconds: 32));
        expect(native.collaboration.qualityCalls, 4);
      } finally {
        session.dispose();
      }
    },
  );

  testWidgets(
    'a reply for the previous display cannot suppress quality negotiation on the new display',
    (tester) async {
      final native = MenuDesktopFixture();
      final session = _session(native);
      try {
        session.preferredQuality = session.preferredQuality.withCaps(fps: 0);
        final response = native.collaboration.pendingQuality = Completer();
        session.present(WallPresentation.full);
        await tester.pump();
        native.info = const DesktopInfo(
          selected: 'second',
          generation: 2,
          sourceWidth: 2560,
          sourceHeight: 1440,
        );
        session.poll();
        response.complete(session.preferredQuality);
        await tester.pump();
        expect(native.collaboration.qualityCalls, 2);
        expect(session.appliedQuality, same(session.preferredQuality));
      } finally {
        session.dispose();
      }
    },
  );

  testWidgets(
    'disconnect all refreshes history once and leaves detached sessions alone',
    (tester) async {
      final ended = <String?>[];
      final wall = WallController(MenuDesktopFixture(), onEnded: ended.add);
      try {
        for (final id in [1, 2, 3]) {
          wall.add(_launch(id));
        }
        wall.sessions.last.inWindow = true;
        wall.disconnectAll();
        expect(wall.sessions.single.viewer, 3);
        expect(ended, [null]);
        wall.disconnectAll();
        expect(ended, [null]);
      } finally {
        wall.dispose();
      }
    },
  );
  testWidgets('chooses wall columns and opens quick connection in place', (
    tester,
  ) async {
    await tester.binding.setSurfaceSize(const Size(1100, 650));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(
      TwinsillApp(validator: RustTargetValidator.tryLoad()),
    );
    await tester.tap(find.text('屏幕墙'));
    await tester.pumpAndSettle();
    expect(find.text('已开 0'), findsOneWidget);

    var columnLabel = '自动列数';
    for (final columns in [2, 3, 4, 8]) {
      await tester.tap(find.text(columnLabel));
      await tester.pumpAndSettle();
      await tester.tap(find.text('$columns'));
      await tester.pumpAndSettle();
      columnLabel = '$columns 列';
      expect(find.text(columnLabel), findsOneWidget);
    }
    await tester.tap(find.text('8 列'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('自动'));
    await tester.pumpAndSettle();
    expect(find.text('自动列数'), findsOneWidget);

    await tester.tap(find.text('连接设备'));
    await tester.pumpAndSettle();
    expect(find.text('快速连接设备'), findsOneWidget);
    await tester.enterText(find.byType(TextField).last, 'Ab12Cd');
    await tester.tap(find.text('局域网直连'));
    await tester.pumpAndSettle();
    expect(
      tester.widget<TextField>(find.byType(TextField).last).controller!.text,
      isEmpty,
    );
    expect(find.text('53980'), findsOneWidget);
  });

  testWidgets('presents honest media state and applies local zoom in focus', (
    tester,
  ) async {
    final native = NativeDesktop.tryLoad(NativePreview.tryLoad())!;
    final wall = WallController(null, onEnded: (_) {});
    final session =
        WallSession(
            native,
            const SessionWindowLaunch(
              viewer: 17,
              address: '127.0.0.1',
              port: 53980,
              origin: null,
              settings: DesktopSettings(),
              saved: false,
            ),
          )
          ..frames = const PreviewState(status: 2, width: 1920, height: 1080)
          ..info = const DesktopInfo(
            route: 'relay',
            rttMs: 12.0,
            decodeFps: 29.8,
          )
          ..texture = 27
          ..grant = 0;
    addTearDown(wall.dispose);
    addTearDown(session.dispose);
    await tester.binding.setSurfaceSize(const Size(1100, 720));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(
      MaterialApp(
        theme: nexdeskTheme(Brightness.dark),
        home: Scaffold(
          body: FocusSessionView(wall: wall, session: session),
        ),
      ),
    );
    expect(find.text('中继'), findsOneWidget);
    expect(find.text('30 fps · 12 ms'), findsOneWidget);
    await _tap(tester, '显示');
    expect(
      tester
          .widget<NdMenuItem>(find.widgetWithText(NdMenuItem, '连接与媒体统计'))
          .hint,
      '实收 1920×1080 · 30 fps · 12 ms · 中继',
    );
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    await _openResolution(tester);
    await _tap(tester, '屏幕分辨率');
    expect(find.text('未授予物理分辨率权限'), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    await _tap(tester, '画面窗口适配');
    await _tap(tester, '1:1 原始像素');
    expect(
      tester.widget<RemoteSurface>(find.byType(RemoteSurface)).scale,
      SurfaceScale.original,
    );
  }, skip: const String.fromEnvironment('NEXDESK_CORE_LIBRARY').isEmpty);
}

Future<void> _openResolution(WidgetTester tester) async {
  final anchor = find.byKey(const ValueKey('session-display-trigger'));
  await tester.ensureVisible(anchor);
  await tester.tap(anchor);
  await tester.pumpAndSettle();
}

Future<void> _tap(
  WidgetTester tester,
  String label, {
  bool option = false,
}) async {
  final finder = option
      ? find.widgetWithText(NdMenuItem, label)
      : find.text(label).last;
  await tester.ensureVisible(finder);
  await tester.tap(finder);
  await tester.pumpAndSettle();
}

SessionWindowLaunch _launch(int viewer) => SessionWindowLaunch(
  viewer: viewer,
  address: '192.168.1.$viewer',
  port: 53980,
  origin: null,
  settings: const DesktopSettings(),
  saved: false,
);

WallSession _session(MenuDesktopFixture native) =>
    WallSession(native, _launch(1))
      ..frames = native.preview.inspect(1)
      ..info = native.info
      ..grant = CollaborationCapability.display.bit;

Future<WallSession> _focusWall(WidgetTester tester, WallController wall) async {
  await tester.binding.setSurfaceSize(const Size(1250, 820));
  addTearDown(() => tester.binding.setSurfaceSize(null));
  wall.show(true);
  wall.add(_launch(1));
  wall.focus(wall.sessions.first);
  await tester.pumpWidget(
    MaterialApp(
      theme: nexdeskTheme(Brightness.light),
      home: Scaffold(
        body: ListenableBuilder(
          listenable: wall,
          builder: (_, _) {
            final session = wall.focused;
            return session == null
                ? const Text('屏幕墙')
                : FocusSessionView(
                    key: ValueKey(session.viewer),
                    wall: wall,
                    session: session,
                  );
          },
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
  return wall.focused!;
}

Future<void> _chord(WidgetTester tester, LogicalKeyboardKey key) async {
  await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
  await tester.sendKeyDownEvent(LogicalKeyboardKey.altLeft);
  await tester.sendKeyEvent(key);
  await tester.sendKeyUpEvent(LogicalKeyboardKey.altLeft);
  await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
  await tester.pump();
}
