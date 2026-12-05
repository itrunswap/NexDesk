import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:twinsill_desktop/connection/desktop_settings.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/lan/session_screen.dart';
import 'package:twinsill_desktop/lan/session_window.dart';
import 'package:twinsill_desktop/preview/native_preview.dart';

void main(List<String> args) {
  WidgetsFlutterBinding.ensureInitialized();
  final qa = Directory(Platform.environment['NEXDESK_VISIBILITY_QA']!);
  final native = NativeDesktop.tryLoad(NativePreview.tryLoad())!;
  if (args.length == 2 && args.first == SessionWindowLaunch.argument) {
    final launch = SessionWindowLaunch.decode(args.last);
    runApp(
      MaterialApp(
        home: LanSessionScreen(native: native, launch: launch),
      ),
    );
    return;
  }
  runApp(const MaterialApp(home: Scaffold(body: Text('NexDesk video QA'))));
  WidgetsBinding.instance.addPostFrameCallback(
    (_) => unawaited(verify(native, qa)),
  );
}

Future<void> verify(NativeDesktop native, Directory qa) async {
  final report = File('${qa.path}/samples.jsonl');
  void log(Map<String, Object?> fields) => report.writeAsStringSync(
    '${jsonEncode(fields)}\n',
    mode: FileMode.append,
    flush: true,
  );
  try {
    final config =
        jsonDecode(File('${qa.path}/fixture.json').readAsStringSync()) as Map;
    final port = config['port'] as int;
    final viewer = native.connect(
      '127.0.0.1',
      port,
      config['code'] as String,
      control: false,
      remember: false,
      stored: false,
      capabilities: 0,
    );
    if (viewer <= 0) throw StateError('No viewer');
    final connectTimer = Stopwatch()..start();
    while (native.preview.inspect(viewer).status != 2) {
      if (native.preview.inspect(viewer).status == 12) {
        if (native.inspect(viewer).identity != config['identity']) {
          throw StateError('Identity changed');
        }
        native.trust(viewer);
      }
      if (connectTimer.elapsed.inSeconds > 15) {
        throw StateError('Connection timeout');
      }
      await Future<void>.delayed(const Duration(milliseconds: 50));
    }
    final launch = SessionWindowLaunch(
      viewer: viewer,
      address: '127.0.0.1',
      port: port,
      origin: null,
      settings: const DesktopSettings(),
      saved: false,
    );
    if (!await SessionWindow.open(launch, config['title'] as String)) {
      throw StateError('No session window');
    }
    final stop = File('${qa.path}/stop');
    while (!stop.existsSync()) {
      final state = native.preview.inspect(viewer);
      final response = await native.collaboration!.remote(
        viewer,
        'diagnostics',
      );
      final media = (response['ok'] as Map)['media'] as Map;
      log({
        'status': state.status,
        'presented': state.presented,
        'encoded': media['video_frames'],
        'bytes': media['video_bytes'],
      });
      await Future<void>.delayed(const Duration(milliseconds: 300));
    }
    await native.preview.stop(viewer);
    exit(0);
  } catch (error) {
    log({'error': error.toString()});
    exit(1);
  }
}
