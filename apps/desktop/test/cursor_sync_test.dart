import 'dart:async';

import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/lan/remote_surface.dart';

void main() {
  test(
    'maps all twelve system cursor shapes and defaults unknown peers to arrow',
    () {
      expect(List.generate(12, remoteCursor), [
        SystemMouseCursors.basic,
        SystemMouseCursors.text,
        SystemMouseCursors.click,
        SystemMouseCursors.wait,
        SystemMouseCursors.precise,
        SystemMouseCursors.resizeUpDown,
        SystemMouseCursors.resizeLeftRight,
        SystemMouseCursors.resizeUpLeftDownRight,
        SystemMouseCursors.resizeUpRightDownLeft,
        SystemMouseCursors.move,
        SystemMouseCursors.forbidden,
        SystemMouseCursors.none,
      ]);
      expect(remoteCursor(255), SystemMouseCursors.basic);
    },
  );

  testWidgets(
    'only an interactive full surface applies remote cursor changes under a stationary mouse',
    (tester) async {
      final changes = StreamController<int>.broadcast(sync: true);
      final focus = FocusNode();
      addTearDown(focus.dispose);
      Stream<int> cursorChanges(int viewer) {
        expect(viewer, 7);
        return changes.stream;
      }

      Future<void> showSurface({
        required bool canInput,
        bool preview = false,
      }) => tester.pumpWidget(
        MaterialApp(
          home: RemoteSurface(
            viewer: 7,
            texture: 1,
            generation: 1,
            frameWidth: 800,
            frameHeight: 600,
            focus: focus,
            canInput: canInput,
            onOpenPreview: preview ? () {} : null,
            send: (
              viewer,
              action, {
              generation = 0,
              x = 0,
              y = 0,
              code = 0,
              down = false,
            }) => true,
            cursorChanges: cursorChanges,
          ),
        ),
      );
      await showSurface(canInput: true);
      final mouse = TestPointer(1, PointerDeviceKind.mouse);
      await tester.sendEventToBinding(
        mouse.addPointer(
          location: tester.getCenter(find.byType(RemoteSurface)),
        ),
      );
      MouseCursor? activeCursor() =>
          tester.binding.mouseTracker.debugDeviceActiveCursor(mouse.device);

      changes.add(11);
      await tester.pump();
      expect(activeCursor(), SystemMouseCursors.none);

      // Viewing only or opening the session menu disables input for this surface.
      await showSurface(canInput: false);
      expect(activeCursor(), SystemMouseCursors.basic);
      changes.add(1);
      await tester.pump();
      expect(activeCursor(), SystemMouseCursors.basic);
      await showSurface(canInput: true);
      expect(activeCursor(), SystemMouseCursors.text);

      await showSurface(canInput: true, preview: true);
      changes.add(11);
      await tester.pump();
      expect(activeCursor(), SystemMouseCursors.basic);
      await showSurface(canInput: false, preview: true);
      expect(activeCursor(), SystemMouseCursors.basic);
      await showSurface(canInput: true);
      expect(activeCursor(), SystemMouseCursors.none);
      await tester.sendEventToBinding(mouse.removePointer());
      await tester.pumpWidget(const SizedBox());
      expect(changes.hasListener, isFalse);
      unawaited(changes.close());
    },
  );
}
