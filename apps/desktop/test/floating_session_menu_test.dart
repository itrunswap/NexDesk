import 'dart:async';

import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/connection/desktop_settings.dart';
import 'package:twinsill_desktop/ui/components/nd_components.dart';
import 'package:twinsill_desktop/connection/video_quality.dart';
import 'package:twinsill_desktop/lan/native_collaboration.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/lan/remote_surface.dart';
import 'package:twinsill_desktop/lan/session_screen.dart';
import 'package:twinsill_desktop/lan/session_window.dart';
import 'package:twinsill_desktop/session/cascading_menu.dart';
import 'package:twinsill_desktop/session/session_display_menu.dart';
import 'package:twinsill_desktop/ui/nexdesk_theme.dart';

import '../test_support/session_menu_fixture.dart';

const _channel = MethodChannel('dev.nexdesk/session_window');
final _ball = find.byTooltip('独立窗口悬浮控制菜单');
final _rootPanel = find.ancestor(
  of: find.text('结束远控'),
  matching: find.byKey(const ValueKey('nd-menu-panel')),
);

Finder _branch(String label) => find.byWidgetPredicate(
  (widget) => widget is NdSubmenu && widget.label == label,
);

Future<void> _open(
  WidgetTester tester,
  MenuDesktopFixture native, {
  Size size = const Size(1150, 780),
}) async {
  await tester.binding.setSurfaceSize(size);
  addTearDown(() => tester.binding.setSurfaceSize(null));
  await tester.pumpWidget(
    MaterialApp(
      theme: nexdeskTheme(Brightness.light),
      home: LanSessionScreen(
        native: native,
        launch: const SessionWindowLaunch(
          viewer: 7,
          address: '123456789',
          port: 0,
          origin: 'https://example.test',
          settings: DesktopSettings(),
          saved: false,
          identity: 'local-fixture-identity',
        ),
      ),
    ),
  );
  await tester.pump(const Duration(milliseconds: 110));
  await tester.pumpAndSettle();
}

Future<void> _tap(WidgetTester tester, Finder target) async {
  await tester.ensureVisible(target);
  await tester.tap(target);
  await tester.pumpAndSettle();
}

void main() {
  test(
    'true color defaults follow the preset and serializes a manual override',
    () {
      expect(SessionQualityPreset.automatic.at(60).wantsChroma444, isTrue);
      expect(SessionQualityPreset.smooth.at(60).wantsChroma444, isFalse);
      final disabled = SessionQualityPreset.high
          .at(60)
          .withCaps(chroma444: false);
      expect(disabled.toJson()['chroma_444'], isFalse);
      expect(
        VideoQuality.fromJson(disabled.toJson()).matches(disabled),
        isTrue,
      );
    },
  );

  testWidgets('true color policy and the 1:1 shortcut use separate controls', (
    tester,
  ) async {
    final native = MenuDesktopFixture()
      ..info = const DesktopInfo(
        transportEngine: 'native-udp-v1',
        chroma444: true,
        chroma444Available: true,
      );
    await _open(tester, native);
    await _tap(tester, _ball);
    await _tap(tester, _branch('显示'));
    await _tap(tester, find.text('真彩 4:4:4'));
    expect(native.collaboration.qualities.last.chroma444, isFalse);
    final calls = native.collaboration.qualityCalls;
    final shortcut = find.text('1:1 原始像素');
    final displayMenu = find.byType(SessionDisplayMenu);
    final menu = tester.element(displayMenu);
    final measurements = tester
        .widget<SessionDisplayMenu>(displayMenu)
        .session
        .measurements;
    measurements.latest = null;
    menu.markNeedsBuild();
    await tester.pump();
    await _tap(tester, _branch('画面窗口适配'));
    expect(find.text('窗口匹配画面尺寸'), findsOneWidget);
    await _tap(tester, shortcut);
    expect(
      tester.widget<RemoteSurface>(find.byType(RemoteSurface)).scale,
      SurfaceScale.original,
    );
    expect(native.collaboration.qualityCalls, calls);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets(
    'toolbar volume changes and mute restore run inside the anchored panel',
    (tester) async {
      final native = MenuDesktopFixture();
      native.collaboration.grant |= CollaborationCapability.audio.bit;
      await _open(tester, native);
      final volume = find.byTooltip('音量与静音');
      await _tap(tester, volume);
      expect(find.byType(NdModal), findsNothing);
      final slider = tester.widget<NdSlider>(find.byType(NdSlider));
      slider.onChanged!(55);
      slider.onChangeEnd!(55);
      await tester.pumpAndSettle();
      expect(find.text('55%'), findsOneWidget);
      final mute = find.widgetWithText(NdMenuItem, '静音');
      await _tap(tester, mute);
      expect(tester.widget<NdMenuItem>(mute).toggle, isTrue);
      expect(
        find.descendant(
          of: volume,
          matching: find.byIcon(Icons.volume_off_outlined),
        ),
        findsOneWidget,
      );
      await _tap(tester, mute);
      expect(tester.widget<NdMenuItem>(mute).toggle, isFalse);
      expect(
        native.collaboration.requests
            .where((r) => r['operation'] == 'volume')
            .map((r) => r['level']),
        [55, 0, 55],
      );
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'render acceleration rebinds the texture and accepts a runtime fallback',
    (tester) async {
      final native = MenuDesktopFixture()
        ..info = const DesktopInfo(renderBackend: 'cpu');
      final messenger = tester.binding.defaultBinaryMessenger;
      final settings = <Object?>[];
      messenger.setMockMethodCallHandler(_channel, (call) async {
        if (call.method == 'displayPreferences') {
          if ((call.arguments as Map).isNotEmpty) settings.add(call.arguments);
          return {'accelerated_rendering': true};
        }
        return true;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(_channel, null));
      await _open(tester, native);
      await _tap(tester, _ball);
      await _tap(tester, _branch('显示'));
      await _tap(tester, find.text('高级设置'));
      await _tap(tester, find.text('渲染加速'));
      expect(native.preview.acceleration, [true]);
      expect(settings, [
        {'key': 'accelerated_rendering', 'value': true},
      ]);
      final surface = find.byType(RemoteSurface);
      expect(tester.widget<RemoteSurface>(surface).texture, 8);
      native.preview.textureFallback?.call(9);
      await tester.pump();
      expect(tester.widget<RemoteSurface>(surface).texture, 9);
      await tester.pumpWidget(const SizedBox.shrink());
    },
    variant: const TargetPlatformVariant({TargetPlatform.windows}),
  );

  testWidgets(
    'the root menu clears the ball and every branch draws one chevron',
    (tester) async {
      await _open(tester, MenuDesktopFixture());
      final ball = tester.getRect(_ball);
      await _tap(tester, _ball);
      final panel = tester.getRect(_rootPanel);
      expect(panel.top - ball.bottom, closeTo(8, .01));
      expect(panel.left, closeTo(ball.left, .01));
      expect(panel.overlaps(ball), isFalse);

      Finder chevron(String label) => find.descendant(
        of: _branch(label),
        matching: find.byIcon(Icons.chevron_right),
      );
      expect(chevron('控制'), findsOneWidget);
      await _tap(tester, _branch('显示'));
      final quality = _branch('画质调整');
      final value = find.descendant(of: quality, matching: find.text('自动'));
      expect(chevron('画质调整'), findsOneWidget);
      expect(
        tester.getTopLeft(chevron('画质调整')).dx - tester.getTopRight(value).dx,
        closeTo(4, .01),
      );
      expect(
        find.descendant(of: quality, matching: find.byIcon(Icons.arrow_right)),
        findsNothing,
      );
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'submenu flips left and stays open while crossing a neighboring row',
    (tester) async {
      await tester.binding.setSurfaceSize(const Size(920, 620));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(
        MaterialApp(
          theme: nexdeskTheme(Brightness.light),
          home: Scaffold(
            body: Align(
              alignment: Alignment.topRight,
              child: Padding(
                padding: const EdgeInsets.all(24),
                child: NdMenu(
                  anchor: (menu) => NdButton(
                    onPressed: menu.toggle,
                    child: const Text('菜单入口'),
                  ),
                  items: [
                    NdSubmenu('菜单分支', [
                      NdMenuItem('分支选项', onPressed: () {}),
                    ], width: 168),
                    NdMenuItem('相邻操作', onPressed: () {}),
                  ],
                ),
              ),
            ),
          ),
        ),
      );
      await _tap(tester, find.text('菜单入口'));
      final panes = find.byKey(const ValueKey('nd-menu-panel'));
      final root = tester.getRect(panes);
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.addPointer(location: tester.getCenter(_branch('菜单分支')));
      await tester.pump(const Duration(milliseconds: 200));
      await tester.pumpAndSettle();
      final child = [
        for (var i = 0; i < panes.evaluate().length; i++)
          tester.getRect(panes.at(i)),
      ].singleWhere((rect) => rect.width == 168);
      expect(root.left - child.right, 6);
      expect(root.overlaps(child), isFalse);
      expect(child.left, greaterThanOrEqualTo(8));

      await mouse.moveTo(tester.getCenter(find.text('相邻操作')));
      await tester.pump(const Duration(milliseconds: 80));
      await mouse.moveTo(tester.getCenter(find.text('分支选项')));
      await tester.pump(const Duration(milliseconds: 260));
      await tester.pumpAndSettle();
      expect(find.text('分支选项'), findsOneWidget);
      expect(find.byType(MenuAnchor), findsNothing);
      await mouse.removePointer();
    },
  );

  testWidgets(
    'ball drags to the viewport edge, nested display menus open by hover and escape releases input',
    (tester) async {
      final native = MenuDesktopFixture(control: true);
      await _open(tester, native, size: const Size(570, 560));
      final surface = find.byType(RemoteSurface);
      final original = tester.getRect(surface);
      await tester.drag(_ball, const Offset(1000, 900));
      await tester.pumpAndSettle();
      final rect = tester.getRect(_ball);
      expect(rect.right, closeTo(570, 1));
      expect(rect.bottom, closeTo(560, 1));
      await _tap(tester, _ball);
      final panel = tester.getRect(_rootPanel);
      expect(rect.top - panel.bottom, closeTo(8, .01));
      expect(tester.getRect(surface), original);
      expect(tester.widget<RemoteSurface>(surface).canInput, isFalse);
      expect(find.text('被控本地外放'), findsNothing);
      expect(find.text('阶段 2'), findsOneWidget);
      expect(find.byType(SessionDisplayMenu), findsOneWidget);
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.addPointer();
      await mouse.moveTo(tester.getCenter(_branch('显示')));
      await tester.pump(const Duration(milliseconds: 260));
      await tester.pumpAndSettle();
      expect(find.text('画质调整'), findsOneWidget);
      await mouse.moveTo(tester.getCenter(find.text('高级设置')));
      await tester.pump(const Duration(milliseconds: 260));
      await tester.pumpAndSettle();
      await _tap(tester, find.text('带宽限制'));
      final choice = find.widgetWithText(NdMenuItem, '50 Mbps');
      await tester.ensureVisible(choice);
      expect(tester.getRect(choice).left, greaterThanOrEqualTo(0));
      expect(tester.getRect(choice).right, lessThanOrEqualTo(570));
      for (final label in ['50 Mbps', '固定帧率', '画质调整']) {
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await tester.pumpAndSettle();
        expect(find.text(label), findsNothing);
        expect(find.text('结束远控'), findsOneWidget);
        expect(tester.widget<RemoteSurface>(surface).canInput, isFalse);
      }
      await tester.sendKeyDownEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      expect(find.text('结束远控'), findsNothing);
      expect(native.actions.last.action, DesktopAction.release);
      // The user can return focus to the desktop before releasing Escape.
      tester.widget<RemoteSurface>(surface).focus.requestFocus();
      await tester.pump();
      expect(tester.widget<RemoteSurface>(surface).focus.hasFocus, isTrue);
      native.actions.clear();
      await tester.sendKeyUpEvent(LogicalKeyboardKey.escape);
      expect(
        native.actions.where((a) => a.action == DesktopAction.key),
        isEmpty,
      );
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      expect(
        native.actions
            .where((a) => a.action == DesktopAction.key)
            .map((a) => a.down),
        [true, false],
      );
      await mouse.removePointer();
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'a compact window scrolls the floating menu beside the space reserved for the ball',
    (tester) async {
      tester.platformDispatcher.textScaleFactorTestValue = 2;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      await _open(tester, MenuDesktopFixture(), size: const Size(450, 350));
      await tester.drag(_ball, const Offset(100, 125));
      await tester.pumpAndSettle();
      final ball = tester.getRect(_ball);
      await _tap(tester, _ball);
      final panel = tester.getRect(_rootPanel);
      expect(panel.width, 272);
      expect(panel.overlaps(ball), isFalse);
      expect(
        panel.top > ball.bottom
            ? panel.top - ball.bottom
            : ball.top - panel.bottom,
        closeTo(8, .01),
      );
      expect(find.text('隐私屏 & 虚拟屏'), findsNothing);
      final last = find.text('结束远控');
      await tester.ensureVisible(last);
      await tester.pumpAndSettle();
      expect(last.hitTestable(), findsOneWidget);
      await _tap(tester, find.text('阶段 2'));
      expect(
        tester
            .widget<NdMenuItem>(find.widgetWithText(NdMenuItem, '隐私屏 & 虚拟屏'))
            .onPressed,
        isNull,
      );
      await _tap(tester, _ball);
      expect(last, findsNothing);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'floating controls honor grants, keep window commands local, and copy only masked metadata',
    (tester) async {
      final native = MenuDesktopFixture();
      native.collaboration.grant = 0;
      final messenger = tester.binding.defaultBinaryMessenger;
      final commands = <String>[];
      String? copied;
      messenger.setMockMethodCallHandler(_channel, (call) async {
        commands.add(call.method);
        return call.method == 'displayPreferences' ? <String, Object?>{} : true;
      });
      messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
        if (call.method == 'Clipboard.setData') {
          copied = (call.arguments as Map)['text'] as String?;
        }
        return null;
      });
      addTearDown(() {
        messenger.setMockMethodCallHandler(_channel, null);
        messenger.setMockMethodCallHandler(SystemChannels.platform, null);
      });
      await _open(tester, native);
      await _tap(tester, _ball);
      expect(
        tester
            .widget<NdMenuItem>(find.widgetWithText(NdMenuItem, '文件传输'))
            .onPressed,
        isNull,
      );
      await _tap(tester, find.text('控制'));
      expect(
        tester
            .widget<NdMenuItem>(
              find.widgetWithText(NdMenuItem, '发送 Ctrl + Alt + Del'),
            )
            .onPressed,
        isNull,
      );
      expect(
        tester
            .widget<NdMenuItem>(find.widgetWithText(NdMenuItem, '输入文本'))
            .onPressed,
        isNull,
      );
      await tester.tapAt(const Offset(1000, 650));
      await tester.pumpAndSettle();
      expect(find.text('文件传输'), findsNothing);
      await _tap(tester, _ball);
      await _tap(tester, find.text('复制被控信息'));
      expect(copied, contains('123 *** 789'));
      expect(copied, isNot(contains('123456789')));
      expect(copied, isNot(contains('identity')));
      expect(copied, isNot(contains('example.test')));
      await _tap(tester, _ball);
      await _tap(tester, find.byTooltip('最小化窗口'));
      expect(commands, contains('minimize'));
      await _tap(tester, _ball);
      await _tap(tester, find.text('结束远控'));
      expect(find.text('断开远程连接？'), findsOneWidget);
      await _tap(tester, find.text('继续会话'));
      expect(find.byType(RemoteSurface), findsOneWidget);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'advanced preferences save individual fields, transport changes wait for ACK and scale stays local',
    (tester) async {
      final native = MenuDesktopFixture();
      final saved = <String, Object?>{'vsync': false};
      final changes = <String>[];
      final messenger = tester.binding.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(_channel, (call) async {
        final args = call.arguments as Map;
        if (args['key'] case final String key) {
          changes.add(key);
          saved[key] = args['value'];
        }
        return saved;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(_channel, null));
      await _open(tester, native);
      await _tap(tester, _ball);
      await _tap(tester, _branch('显示'));
      await _tap(tester, find.text('高级设置'));
      for (final label in ['渲染加速', '垂直同步', '硬解优先', '根据被控分辨率缩放鼠标大小']) {
        expect(find.text('$label · 阶段 2'), findsNothing);
      }
      expect(find.text('硬编优先'), findsNothing);
      final slider = tester.widget<Slider>(find.byType(Slider));
      expect(slider.divisions, 30);
      slider.onChangeEnd!(240);
      await tester.pumpAndSettle();
      expect(saved['sharpness'], 240);
      expect(native.preview.sharpened, [240]);
      expect(changes, ['sharpness']);
      await _tap(tester, _ball);
      final sent = native.collaboration.qualityCalls;
      await _tap(tester, _ball);
      await _tap(tester, _branch('显示'));
      await _tap(tester, find.text('画面窗口适配'));
      await _tap(tester, find.text('1:1 原始像素'));
      expect(
        tester.widget<RemoteSurface>(find.byType(RemoteSurface)).scale,
        SurfaceScale.original,
      );
      expect(native.collaboration.qualityCalls, sent);
      native.collaboration.pendingQuality = Completer();
      final ack = native.collaboration.pendingQuality!;
      await _tap(tester, _ball);
      await _tap(tester, _branch('显示'));
      await _tap(tester, find.text('画质调整'));
      await _tap(tester, find.widgetWithText(NdMenuItem, '原画'));
      expect(native.collaboration.qualities.last.maxMbps, 48);
      expect(
        native.localCalls.last['preset'],
        isNot(containsPair('quality', containsPair('preset', 'clear'))),
      );
      ack.complete(
        const VideoQuality(profile: VideoProfile.clear, maxMbps: 48),
      );
      await tester.pumpAndSettle();
      expect(native.localCalls.last.toString(), contains('max_mbps: 48'));
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'fast refresh waits for the host and the media status uses current receiver stats',
    (tester) async {
      final native = MenuDesktopFixture()
        ..info = DesktopInfo.fromJson({
          'desktop': {'hardware_encoding': true},
          'video_codec': 'video/H264',
          'route': 'direct',
          'decode_fps': 60,
          'rtt_ms': 12,
          'receive_kbps': 14200,
        });
      await _open(tester, native);
      await _tap(tester, _ball);
      await _tap(tester, _branch('显示'));
      final refresh = find.widgetWithText(NdMenuItem, '极速刷新模式');
      bool? enabled() => tester.widget<NdMenuItem>(refresh).toggle;
      expect(enabled(), false);
      final rejected = native.collaboration.pendingQuality = Completer();
      await _tap(tester, find.text('极速刷新模式'));
      expect(native.collaboration.qualities.last.lowLatency, isTrue);
      expect(enabled(), false);
      rejected.complete(
        const VideoQuality(),
      ); // Legacy host omits the new flag.
      await tester.pumpAndSettle();
      expect(enabled(), false);

      final confirmed = native.collaboration.pendingQuality = Completer();
      await _tap(tester, find.text('极速刷新模式'));
      expect(enabled(), false);
      confirmed.complete(native.collaboration.qualities.last);
      await tester.pumpAndSettle();
      expect(enabled(), true);
      expect(native.localCalls.last.toString(), contains('low_latency: true'));
      await _tap(tester, find.text('媒体状态条'));
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      expect(
        find.text('H.264 硬编 · 1920×1080 · 60 fps · 14.2 Mbps · 12 ms · 直连'),
        findsOneWidget,
      );
      expect(native.collaboration.calls, isNot(contains('diagnostics')));
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'sharpness holds the released value until save and restores the last confirmed value on failure',
    (tester) async {
      final native = MenuDesktopFixture();
      final messenger = tester.binding.defaultBinaryMessenger;
      final writes = <int>[];
      var reply = Completer<Map<String, Object?>?>();
      messenger.setMockMethodCallHandler(_channel, (call) async {
        if (call.method != 'displayPreferences') return null;
        final args = call.arguments as Map;
        if (args['key'] != 'sharpness') return {'sharpness': 100};
        writes.add(args['value'] as int);
        return reply.future;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(_channel, null));
      await _open(tester, native);
      await _tap(tester, _ball);
      await _tap(tester, _branch('显示'));
      await _tap(tester, find.text('高级设置'));
      Slider slider() => tester.widget<Slider>(find.byType(Slider));
      final heading = find.text('锐化强度');
      final caption = find.text('100% 保留原始边缘');
      expect(tester.getTopLeft(heading).dx, tester.getTopLeft(caption).dx);
      expect(
        tester.getTopLeft(heading).dx,
        tester.getTopLeft(find.byType(Slider)).dx,
      );
      expect(slider().semanticFormatterCallback!(240), '240%');
      Future<int> releaseAt(double fraction) async {
        final bounds = tester.getRect(find.byType(Slider));
        final drag = await tester.startGesture(bounds.center);
        await drag.moveTo(
          Offset(bounds.left + bounds.width * fraction, bounds.center.dy),
        );
        await tester.pump();
        final value = slider().value.toInt();
        await drag.up();
        await tester.pump(const Duration(milliseconds: 50));
        expect(slider().value, value);
        expect(find.text('$value%'), findsOneWidget);
        await tester.tapAt(bounds.center);
        await tester.pump(const Duration(milliseconds: 250));
        expect(slider().value, value);
        expect(native.preview.sharpened.last, value);
        return value;
      }

      final first = await releaseAt(.62);
      expect(first, greaterThan(100));
      reply.complete({'sharpness': first});
      await tester.pumpAndSettle();
      expect(slider().value, first);
      reply = Completer();
      final second = await releaseAt(.84);
      expect(second, greaterThan(first));
      reply.complete(null);
      await tester.pumpAndSettle();
      expect(slider().value, first);
      expect(slider().onChanged, isNotNull);
      expect(native.preview.sharpened, [first, second, first]);
      expect(writes, [first, second]);
      expect(find.text('显示偏好未保存，请稍后重试。'), findsOneWidget);
      reply = Completer();
      expect(await releaseAt(.84), second);
      reply.complete({'sharpness': second});
      await tester.pumpAndSettle();
      expect(slider().value, second);
      expect(writes, [first, second, second]);
      // A failed reply can arrive before the next widget build.
      reply = Completer()..complete(null);
      slider().onChanged!(80);
      slider().onChangeEnd!(80);
      await tester.pumpAndSettle();
      expect(slider().value, second);
      expect(native.preview.sharpened.last, second);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'an independent resolution trial verifies frame dimensions and rolls back on close',
    (tester) async {
      final native = MenuDesktopFixture(control: true);
      await _open(tester, native);
      await _tap(tester, _ball);
      await _tap(tester, _branch('显示'));
      await _tap(tester, find.text('屏幕分辨率'));
      await _tap(tester, find.text('1920 × 1080'));
      expect(find.textContaining('秒后恢复'), findsOneWidget);
      expect(
        tester.widget<RemoteSurface>(find.byType(RemoteSurface)).canInput,
        false,
      );
      final confirm = find.widgetWithText(NdButton, '保留');
      expect(tester.widget<NdButton>(confirm).onPressed, isNull);
      native.info = const DesktopInfo(
        selected: 'first',
        generation: 2,
        sourceWidth: 1280,
        sourceHeight: 720,
        canInput: true,
      );
      await tester.pump(const Duration(milliseconds: 110));
      expect(tester.widget<NdButton>(confirm).onPressed, isNull);
      native.info = const DesktopInfo(
        selected: 'first',
        generation: 3,
        sourceWidth: 1920,
        sourceHeight: 1080,
        canInput: true,
      );
      await tester.pump(const Duration(milliseconds: 110));
      expect(tester.widget<NdButton>(confirm).onPressed, isNotNull);
      await tester.pumpWidget(const SizedBox.shrink());
      expect(native.collaboration.rolledBack, [17]);
    },
  );

  testWidgets(
    'a delayed default cannot overtake a new choice and rejection stays retryable',
    (tester) async {
      final native = MenuDesktopFixture();
      final initial = native.collaboration.pendingQuality =
          Completer<VideoQuality>();
      await _open(tester, native);
      Future<void> preset(String label) async {
        await _tap(tester, _ball);
        await _tap(tester, _branch('显示'));
        await _tap(tester, find.text('画质调整'));
        await _tap(tester, find.widgetWithText(NdMenuItem, label));
      }

      await preset('超清');
      expect(native.collaboration.qualities.length, 1);
      await _tap(tester, _ball);
      await _tap(tester, _branch('显示'));
      expect(
        tester
            .widget<SessionDisplayMenu>(find.byType(SessionDisplayMenu))
            .session
            .changingQuality,
        isTrue,
      );
      await _tap(tester, find.text('画质调整'));
      expect(
        tester
            .widget<NdMenuItem>(find.widgetWithText(NdMenuItem, '高清'))
            .onPressed,
        isNull,
      );
      await _tap(tester, _ball);
      native.collaboration.qualityErrors.add('denied');
      initial.complete(const VideoQuality());
      await tester.pumpAndSettle();
      expect(native.collaboration.qualities.last.maxMbps, 24);
      expect(find.textContaining('被控端未确认画质'), findsOneWidget);
      expect(
        native.localCalls.where((r) => r['operation'] == 'save_session_preset'),
        isEmpty,
      );
      await preset('原画');
      expect(native.localCalls.last.toString(), contains('max_mbps: 48'));
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('macOS shadow lift changes only the texture presentation', (
    tester,
  ) async {
    final native = MenuDesktopFixture();
    await _open(tester, native);
    final sent = native.collaboration.qualityCalls;
    await _tap(tester, _ball);
    await _tap(tester, _branch('显示'));
    await _tap(tester, find.text('高级设置'));
    await _tap(tester, find.text('提亮暗部'));
    expect(
      tester.widget<RemoteSurface>(find.byType(RemoteSurface)).liftShadows,
      isTrue,
    );
    expect(native.collaboration.qualityCalls, sent);
    await tester.pumpWidget(const SizedBox.shrink());
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));
}
