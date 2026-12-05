import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/preview/native_preview.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  final environment = Platform.environment;
  final backend = NativePreview.tryLoad();
  final ip = environment['NEXDESK_PROBE_IP'];
  final port = int.tryParse(environment['NEXDESK_PROBE_PORT'] ?? '');
  final origin = environment['NEXDESK_PROBE_DIRECTORY'];
  final device = environment['NEXDESK_PROBE_DEVICE'];
  final probeMode = environment['NEXDESK_PROBE_MODE'];
  final trueColor = probeMode == 'truecolor';
  final routed = probeMode == 'm4';
  final report = environment['NEXDESK_PROBE_REPORT'];
  if (backend == null ||
      report == null ||
      (routed
          ? origin == null || device == null
          : ip == null || port == null)) {
    stderr.writeln(
      'NexDesk render probe requires a native build and a fixture host.',
    );
    exit(2);
  }
  final code = environment['NEXDESK_PROBE_CODE'] ?? '';
  final identity = environment['NEXDESK_PROBE_IDENTITY'] ?? '';
  final extended = probeMode == 'm3' || trueColor || routed;
  final useDesktop = probeMode == 'm2' || extended;
  final desktop = useDesktop ? NativeDesktop.tryLoad(backend) : null;
  if (useDesktop && desktop == null) exit(2);
  if (extended && desktop?.collaboration == null) exit(2);
  final id = routed
      ? desktop!.connectDirectory(
          origin!,
          device!,
          code,
          control: false,
          remember: false,
          stored: false,
          capabilities: 0,
        )
      : desktop == null
      ? backend.connect(ip!, port!, code, identity)
      : desktop.connect(
          ip!,
          port!,
          code,
          control: false,
          remember: false,
          stored: false,
          capabilities: extended ? 0 : null,
        );
  if (id == 0) exit(2);
  final clock = Stopwatch()..start();
  final drawing = ValueNotifier<int?>(null);
  try {
    final renderer = environment['NEXDESK_PROBE_RENDERER'];
    final texture = await backend.attachTexture(
      id,
      accelerated: renderer != 'cpu',
      onFallback: (texture) => drawing.value = texture,
    );
    if (texture == null) throw StateError('Texture unavailable');
    drawing.value = texture;
    runApp(
      MaterialApp(
        home: Scaffold(
          appBar: AppBar(
            title: Text(
              'NexDesk ${useDesktop ? probeMode?.toUpperCase() : "M1"} 纹理验证',
            ),
          ),
          body: Center(
            child: AspectRatio(
              aspectRatio: 16 / 9,
              child: ValueListenableBuilder(
                valueListenable: drawing,
                builder: (_, texture, _) => Texture(textureId: texture!),
              ),
            ),
          ),
        ),
      ),
    );
    int? firstTextureMs;
    final waits = <int>[];
    var last = 0;
    while (clock.elapsed < const Duration(seconds: 16)) {
      await Future<void>.delayed(const Duration(milliseconds: 25));
      final state = backend.inspect(id);
      if (desktop != null && state.status == 12) {
        if (desktop.inspect(id).identity != identity) {
          throw StateError('Fixture identity changed');
        }
        desktop.trust(id);
      } else if (state.status > 2 && !(useDesktop && state.status == 9)) {
        throw StateError('Viewer status ${state.status}');
      }
      if (state.presented > last) {
        firstTextureMs ??= clock.elapsedMilliseconds;
        waits.add(state.textureWaitUs);
        last = state.presented;
      }
      if (state.presented >= (trueColor ? 6 : 45)) {
        final session = desktop?.collaboration?.inspect(id)['session'] as Map?;
        final media = desktop?.inspect(id);
        if ((renderer == 'gpu_upload' || renderer == 'gpu_native') &&
            media?.renderBackend != renderer) {
          throw StateError('The fixture did not reach GPU rendering.');
        }
        if (trueColor &&
            (media?.chroma444 != true ||
                media?.transportEngine != 'native-udp-v1' ||
                media?.renderBackend != 'gpu_native')) {
          continue;
        }
        if (extended && session?['capabilities'] != 0) {
          throw StateError('Collaboration channels unavailable');
        }
        await backend.stop(id);
        final values = waits..sort();
        await File(report).writeAsString(
          jsonEncode({
            'texture_frames': state.presented,
            'size': [state.width, state.height],
            'first_texture_ms': firstTextureMs,
            'texture_wait_p50_us': values[values.length ~/ 2],
            'texture_wait_p95_us': values[(values.length * 95 - 1) ~/ 100],
            if (probeMode == 'm3') 'm3_session': true,
            if (routed) 'm4_session': true,
            'render_backend': media?.renderBackend,
            'render_ms': media?.renderMs,
            'capture_zero_copy': media?.captureZeroCopy,
            'h264_profile_idc': media?.h264Profile,
            if (trueColor) ...{
              'transport_engine': media?.transportEngine,
              'video_codec': media?.videoCodec,
              'hardware_encoding': media?.hardwareEncoding,
              'chroma_444': media?.chroma444,
              'decode_ms': media?.decodeMs,
            },
          }),
          flush: true,
        );
        exit(0);
      }
    }
    throw StateError('Texture frame deadline');
  } catch (error) {
    await backend.stop(id);
    await File(report).writeAsString(jsonEncode({'failure': '$error'}));
    stderr.writeln('NexDesk render probe failed: $error');
    exit(1);
  } finally {
    drawing.dispose();
  }
}
