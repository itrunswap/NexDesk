import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/lan/remote_surface.dart';

void main() {
  testWidgets('Windows sends the rounded physical viewport size once', (
    tester,
  ) async {
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    tester.view.devicePixelRatio = 1.25;
    tester.view.physicalSize = const Size(1401, 900);
    const channel = MethodChannel('dev.nexdesk/m1_texture');
    final messenger = tester.binding.defaultBinaryMessenger;
    final targets = <(int, int)>[];
    messenger.setMockMethodCallHandler(channel, (call) async {
      expect(call.method, 'presentation');
      final arguments = call.arguments as Map;
      expect(arguments['texture'], 2);
      targets.add((
        arguments['targetWidth'] as int,
        arguments['targetHeight'] as int,
      ));
      return true;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    final focus = FocusNode();
    addTearDown(focus.dispose);

    Future<void> show(SurfaceScale scale) => tester.pumpWidget(
      MaterialApp(
        home: RemoteSurface(
          viewer: 1,
          texture: 2,
          focus: focus,
          frameWidth: 1920,
          frameHeight: 1080,
          generation: 1,
          scale: scale,
          canInput: false,
          send: (
            viewer,
            action, {
            generation = 0,
            x = 0,
            y = 0,
            code = 0,
            down = false,
          }) => true,
        ),
      ),
    );

    await show(SurfaceScale.fit);
    expect(targets, [(1401, 788)]);

    tester.view.devicePixelRatio = 1.5;
    await tester.pump(const Duration(milliseconds: 90));
    expect(targets, [(1401, 788)]);

    tester.view.physicalSize = const Size(1603, 1001);
    await tester.pump();
    expect(targets, hasLength(1));
    await tester.pump(const Duration(milliseconds: 80));
    expect(targets.last, (1603, 902));

    await show(SurfaceScale.original);
    expect(targets.last, (0, 0));
    final drawn = tester.getSize(find.byType(Texture)) * 1.5;
    expect(drawn, const Size(1920, 1080));
  }, variant: const TargetPlatformVariant({TargetPlatform.windows}));

  testWidgets(
    'a preview forwards a single click and reserves a double click for focus',
    (tester) async {
      final focus = FocusNode();
      addTearDown(focus.dispose);
      final clicks = <bool>[];
      var selections = 0, openings = 0;
      await tester.pumpWidget(
        MaterialApp(
          home: RemoteSurface(
            send:
                (
                  viewer,
                  action, {
                  generation = 0,
                  x = 0,
                  y = 0,
                  code = 0,
                  down = false,
                }) {
                  if (action == DesktopAction.button) clicks.add(down);
                  return true;
                },
            viewer: 1,
            texture: 2,
            focus: focus,
            frameWidth: 800,
            frameHeight: 600,
            generation: 3,
            canInput: true,
            onSelectPreview: () => selections++,
            onOpenPreview: () => openings++,
          ),
        ),
      );
      final point = tester.getCenter(find.byType(Texture));
      await tester.tapAt(point, kind: PointerDeviceKind.mouse);
      expect(clicks, isEmpty);
      await tester.pump(kDoubleTapTimeout);
      expect(clicks, [true, false]);
      expect(selections, 1);

      clicks.clear();
      await tester.tapAt(point, kind: PointerDeviceKind.mouse);
      await tester.pump(kDoubleTapMinTime + const Duration(milliseconds: 10));
      await tester.tapAt(point, kind: PointerDeviceKind.mouse);
      await tester.pump(kDoubleTapTimeout);
      expect(openings, 1);
      expect(selections, 1);
      expect(clicks, isEmpty);
    },
  );

  testWidgets('sends wheel and trackpad scroll with a normal cursor', (
    tester,
  ) async {
    final focus = FocusNode();
    addTearDown(focus.dispose);
    final actions = <(DesktopAction, int, int)>[];

    Future<void> showSurface({bool canInput = true}) => tester.pumpWidget(
      MaterialApp(
        home: RemoteSurface(
          send:
              (
                viewer,
                action, {
                generation = 0,
                x = 0,
                y = 0,
                code = 0,
                down = false,
              }) {
                actions.add((action, x, y));
                return true;
              },
          viewer: 1,
          texture: 1,
          focus: focus,
          frameWidth: 800,
          frameHeight: 600,
          generation: 2,
          canInput: canInput,
        ),
      ),
    );

    await showSurface();
    final region = find.descendant(
      of: find.byType(RemoteSurface),
      matching: find.byType(MouseRegion),
    );
    expect(tester.widget<MouseRegion>(region).cursor, SystemMouseCursors.basic);
    final at = tester.getCenter(find.byType(Texture));
    final mouse = TestPointer(1, PointerDeviceKind.mouse);
    await tester.sendEventToBinding(mouse.hover(at));
    // The final position of a short burst must reach the host even if the user
    // stops moving before the next input interval.
    await tester.sendEventToBinding(mouse.hover(at + const Offset(17, 0)));
    await tester.sendEventToBinding(mouse.hover(at + const Offset(33, 0)));
    await tester.pump(const Duration(milliseconds: 4));
    final width = tester.getSize(find.byType(Texture)).width;
    expect(actions.last.$1, DesktopAction.move);
    expect(actions.last.$2, ((0.5 + 33 / width) * 65535).round());
    actions.clear();
    await tester.sendEventToBinding(mouse.scroll(const Offset(4, 20)));
    expect(actions.map((entry) => entry.$1), [
      DesktopAction.move,
      DesktopAction.wheel,
    ]);
    expect(actions.last, (DesktopAction.wheel, 12, -60));

    final pad = TestPointer(2, PointerDeviceKind.trackpad);
    await tester.sendEventToBinding(pad.panZoomStart(at));
    actions.clear();
    await tester.sendEventToBinding(
      pad.panZoomUpdate(at, pan: const Offset(-4, -20)),
    );
    expect(actions.map((entry) => entry.$1), [
      DesktopAction.move,
      DesktopAction.wheel,
    ]);
    expect(actions.last, (DesktopAction.wheel, 12, -60));
    actions.clear();
    await tester.sendEventToBinding(
      pad.panZoomUpdate(at, pan: const Offset(-4, -20.1)),
    );
    await tester.sendEventToBinding(
      pad.panZoomUpdate(at, pan: const Offset(-4, -20.4)),
    );
    expect(actions.last, (DesktopAction.wheel, 0, -1));

    actions.clear();
    await tester.sendEventToBinding(
      pad.panZoomUpdate(at, pan: const Offset(-4, -30), scale: 1.2),
    );
    expect(actions, isEmpty);
    await tester.sendEventToBinding(pad.panZoomEnd());

    await showSurface(canInput: false);
    actions.clear();
    await tester.sendEventToBinding(mouse.scroll(const Offset(0, 20)));
    expect(actions, isEmpty);
  });
}
