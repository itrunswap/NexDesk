import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:twinsill_desktop/connection/desktop_settings.dart';
import 'package:twinsill_desktop/connection/video_quality.dart';
import 'package:twinsill_desktop/lan/connect_dialog.dart';
import 'package:twinsill_desktop/lan/connection_password.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/lan/session_screen.dart';
import 'package:twinsill_desktop/lan/session_window.dart';
import 'package:twinsill_desktop/preview/native_preview.dart';
import 'package:twinsill_desktop/ui/nexdesk_theme.dart';
import 'package:twinsill_desktop/wall/wall_controller.dart';
import 'package:twinsill_desktop/wall/wall_page.dart';

Future<void> main(List<String> arguments) async {
  WidgetsFlutterBinding.ensureInitialized();
  final native = NativeDesktop.tryLoad(NativePreview.tryLoad())!;
  final theme = nexdeskTheme(Brightness.light);
  if (arguments.length == 2 &&
      arguments.first == SessionWindowLaunch.argument) {
    runApp(
      MaterialApp(
        theme: theme,
        home: LanSessionScreen(
          native: native,
          launch: SessionWindowLaunch.decode(arguments.last),
        ),
      ),
    );
    return;
  }
  final inputs = Platform.environment['NEXDESK_WALL_TEST_INPUTS']!;
  final report = File(Platform.environment['NEXDESK_WALL_TEST_REPORT']!);
  final fixtures = jsonDecode(File(inputs).readAsStringSync()) as List;
  final navigator = GlobalKey<NavigatorState>();
  final wall = WallController(native, onEnded: (_) {});
  final closed = <int>[];
  SessionWindow.onClosed((viewer) {
    closed.add(viewer);
    wall.windowClosed(viewer);
  });
  wall.show(true);
  runApp(
    MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: theme,
      navigatorKey: navigator,
      home: Scaffold(
        body: ListenableBuilder(
          listenable: wall,
          builder: (_, _) => WallPage(wall: wall, onConnect: () {}),
        ),
      ),
    ),
  );
  final viewers = <int>[];
  try {
    await _until(() => navigator.currentContext != null, 'home route');
    for (final row in fixtures.cast<Map>()) {
      final port = row['port'] as int;
      final launch = await showDialog<SessionWindowLaunch>(
        context: navigator.currentContext!,
        barrierDismissible: false,
        builder: (_) => ConnectDialog(
          native: native,
          address: '127.0.0.1',
          port: port,
          origin: null,
          settings: const DesktopSettings(),
          label: '屏幕 ${viewers.length + 1}',
          password: ConnectionPassword(
            code: row['code'] as String,
            control: false,
            remember: false,
            stored: false,
            capabilities: 0,
          ),
        ),
      ).timeout(const Duration(seconds: 16));
      if (launch == null) {
        throw StateError('The connection dialog did not return a viewer');
      }
      viewers.add(launch.viewer);
      if (launch.identity != row['identity']) {
        throw StateError('Unexpected fixture identity');
      }
      wall.add(launch);
    }
    final (first, second) = (wall.tiles[0], wall.tiles[1]);
    await _until(
      () =>
          first.texture != null &&
          second.texture != null &&
          viewers.every((id) => native.preview.inspect(id).presented >= 4),
      'two native textures',
    );
    if (first.texture == second.texture) {
      throw StateError('Texture IDs must be independent');
    }
    await _until(
      () => native.inspect(first.viewer).route == 'direct',
      'native media statistics',
    );
    final counts = viewers
        .map((id) => native.preview.inspect(id).presented)
        .toList();
    for (final columns in [2, 3, 4, 0]) {
      wall.setColumns(columns);
      await Future<void>.delayed(const Duration(milliseconds: 180));
    }
    wall.focus(first);
    await _until(
      () => second.texture == null && first.texture != null,
      'focus hides the other tile',
    );
    final changed = await first.changeQuality(
      const VideoQuality(profile: VideoProfile.clear, fps: 60),
    );
    if (changed.fps != 60 || changed.profile != VideoProfile.clear) {
      throw StateError('Quality was not applied');
    }
    wall.back();
    await _until(
      () =>
          native.preview.inspect(second.viewer).presented > counts[1] &&
          second.texture != null,
      'return to wall without reconnecting',
    );
    final beforePop = native.preview.inspect(first.viewer).presented;
    if (!await wall.popOut(first)) {
      throw StateError('Could not pop out the first viewer');
    }
    await _until(() => first.texture == null, 'detach main window texture');
    await _until(
      () => native.preview.inspect(first.viewer).presented > beforePop + 3,
      'independent window renders the existing viewer',
    );
    await native.preview.stop(first.viewer);
    if (!await SessionWindow.requestClose(first.viewer)) {
      throw StateError('Could not close independent window');
    }
    await _until(
      () => closed.contains(first.viewer),
      'independent window close event',
    );
    if (native.preview.inspect(second.viewer).status != 2 || wall.count != 1) {
      throw StateError('Closing a window affected another session');
    }
    wall.disconnectAll();
    if (viewers.any((id) => native.preview.inspect(id).status != 3)) {
      throw StateError('Viewer slots were not released');
    }
    report.writeAsStringSync(
      jsonEncode({
        'native_textures': 2,
        'connection_dialog_handoff': true,
        'columns': [0, 2, 3, 4],
        'focus_returns_live': true,
        'video_quality_confirmed': changed.toJson(),
        'live_window_handoff': true,
        'close_isolated': true,
      }),
    );
  } catch (error, stack) {
    report.writeAsStringSync('$error\n$stack');
    for (final id in viewers) {
      await native.preview.stop(id);
    }
    wall.dispose();
    exit(1);
  }
  wall.dispose();
  exit(0);
}

Future<void> _until(bool Function() condition, String step) async {
  final clock = Stopwatch()..start();
  while (!condition()) {
    if (clock.elapsed > const Duration(seconds: 15)) {
      throw StateError('Timed out: $step');
    }
    await Future<void>.delayed(const Duration(milliseconds: 35));
  }
}
