import 'dart:async';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:twinsill_desktop/connection/desktop_settings.dart';
import 'package:twinsill_desktop/lan/connection_password.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/lan/session_screen.dart';
import 'package:twinsill_desktop/lan/session_window.dart';
import 'package:twinsill_desktop/preview/native_preview.dart';

void main(List<String> arguments) {
  WidgetsFlutterBinding.ensureInitialized();
  final native = NativeDesktop.tryLoad(NativePreview.tryLoad())!;
  if (arguments.length == 2 &&
      arguments.first == SessionWindowLaunch.argument) {
    final launch = SessionWindowLaunch.decode(arguments.last);
    runApp(
      MaterialApp(
        home: LanSessionScreen(native: native, launch: launch),
      ),
    );
    Timer(Duration(seconds: launch.origin == null ? 4 : 7), () async {
      await native.preview.stop(launch.viewer);
      if (!await SessionWindow.close()) exit(4);
    });
    return;
  }
  runApp(const MaterialApp(home: Scaffold(body: Text('NexDesk window test'))));
  unawaited(_verify(native));
}

Future<void> _verify(NativeDesktop native) async {
  final report = File(Platform.environment['NEXDESK_WINDOW_TEST_REPORT']!);
  try {
    final lan = RecentDevice.fromJson(
      (await native.local({'operation': 'recent'}) as List).single as Map,
    );
    final id = RecentDevice.fromDirectory(
      (await native.local({'operation': 'directory_recent'}) as List).single
          as Map,
    );
    const settings = DesktopSettings();
    final handles = <int>[];
    final closed = <int>[];
    SessionWindow.onClosed(closed.add);
    for (final remote in [lan, id]) {
      final request = ConnectionPassword.request(
        permissions: settings.permissions,
        offersCollaboration: true,
        stored: true,
      );
      final handle = native.connectTarget(
        remote.address,
        remote.port,
        remote.origin,
        request,
      );
      if (handle == 0) throw StateError('Failed to start view');
      await _until(() => native.preview.inspect(handle).status == 2);
      final launch = SessionWindowLaunch(
        viewer: handle,
        address: remote.address,
        port: remote.port,
        origin: remote.origin,
        settings: settings,
        saved: true,
      );
      if (!await SessionWindow.open(launch, 'NexDesk · ${remote.label}')) {
        throw StateError('Failed to create view');
      }
      handles.add(handle);
    }
    await _until(
      () => handles.every(
        (handle) => native.preview.inspect(handle).presented > 1,
      ),
    );
    if (!await SessionWindow.focus(handles.first)) {
      throw StateError('Focus failed');
    }
    await _until(() => closed.contains(handles.first));
    final remaining = native.preview.inspect(handles.last);
    if (remaining.status != 2 || await SessionWindow.focus(handles.first)) {
      throw StateError('Closing the first view disturbed window ownership');
    }
    await _until(
      () =>
          native.preview.inspect(handles.last).presented > remaining.presented,
    );
    await _until(() => closed.contains(handles.last));
    if (closed.length != 2 ||
        handles.any((handle) => native.preview.inspect(handle).status != 3)) {
      throw StateError('A viewer or window leaked');
    }
    report.writeAsStringSync(
      'PASS Two real video views, focus, per-window disconnect, and remaining frames after first close.',
    );
    exit(0);
  } catch (error) {
    report.writeAsStringSync(error.toString());
    exit(1);
  }
}

Future<void> _until(bool Function() ready) async {
  final start = Stopwatch()..start();
  while (!ready()) {
    if (start.elapsed > const Duration(seconds: 12)) {
      throw StateError('Window check timed out');
    }
    await Future<void>.delayed(const Duration(milliseconds: 20));
  }
}
