import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/connection/video_quality.dart';
import 'package:twinsill_desktop/lan/native_collaboration.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/lan/physical_display_mode.dart';
import 'package:twinsill_desktop/preview/native_preview.dart';

const slowMode = PhysicalDisplayMode(1920, 1080, 24000);
const fastMode = PhysicalDisplayMode(1920, 1080, 144000);
final modePreviewReply = <String, Object?>{
  'ok': {'token': 17, 'mode': fastMode.toJson(), 'expires_ms': 15000},
};

class MenuDesktopFixture extends Fake implements NativeDesktop {
  MenuDesktopFixture({bool control = false})
    : info = DesktopInfo(
        canInput: control,
        selected: 'first',
        generation: 1,
        sourceWidth: 1920,
        sourceHeight: 1080,
        displays: const [
          DisplayChoice('first', '显示器 1'),
          DisplayChoice('second', '显示器 2'),
        ],
      );
  final localCalls = <Map<String, Object?>>[];
  @override
  Future<Object?> local(Map<String, Object?> request) async {
    localCalls.add(request);
    return {};
  }

  @override
  Stream<int> cursorChanges(int viewer) => const Stream.empty();

  DesktopInfo info;
  @override
  final MenuPreviewFixture preview = MenuPreviewFixture();
  @override
  final MenuCollaborationFixture collaboration = MenuCollaborationFixture();
  final actions =
      <
        ({
          int viewer,
          DesktopAction action,
          int generation,
          String display,
          bool down,
        })
      >[];
  @override
  DesktopInfo inspect(int viewer) => info;
  @override
  bool send(
    int viewer,
    DesktopAction action, {
    int generation = 0,
    int x = 0,
    int y = 0,
    int code = 0,
    bool down = false,
    String display = '',
  }) {
    actions.add((
      viewer: viewer,
      action: action,
      generation: generation,
      display: display,
      down: down,
    ));
    return true;
  }
}

class MenuPreviewFixture extends Fake implements NativePreview {
  final sharpened = <int>[];
  final acceleration = <bool>[];
  void Function(int)? textureFallback;
  @override
  bool setSharpness(int viewer, int percent) {
    sharpened.add(percent);
    return true;
  }

  final fullscreen = <bool>[];
  PreviewState state = const PreviewState(status: 2, width: 1920, height: 1080);
  @override
  PreviewState inspect(int viewer) => state;
  @override
  Future<int?> attachTexture(
    int viewer, {
    bool accelerated = true,
    void Function(int)? onFallback,
  }) async {
    textureFallback = onFallback;
    return viewer;
  }

  @override
  Future<int?> setRenderingAcceleration(int viewer, bool enabled) async {
    acceleration.add(enabled);
    return viewer + 1;
  }

  @override
  Future<void> detachTexture(int viewer) async {}
  @override
  Future<void> stop(int viewer) async {}
  @override
  void setVideoVisible(int viewer, bool visible) {}
  @override
  Future<void> setFullscreen(bool enabled) async => fullscreen.add(enabled);
}

class MenuCollaborationFixture extends Fake implements NativeCollaboration {
  Map<String, Object?> mediaSample = const {};
  @override
  Map<String, Object?> inspect(int viewer) => mediaSample;
  final calls = <String>[];
  final rolledBack = <int>[];
  final qualityErrors = <String>[];
  int qualityCalls = 0;
  final qualities = <VideoQuality>[];
  final requests = <Map<String, Object?>>[];
  int grant = CollaborationCapability.display.bit;
  int volume = 0;
  @override
  Future<Map<String, Object?>> request(
    int viewer,
    Map<String, Object?> request,
  ) async {
    requests.add(request);
    if (request case {'operation': 'volume', 'level': final int level}) {
      volume = level;
    }
    return const {};
  }

  Completer<Map<String, Object?>>? pendingApply,
      pendingConfirm,
      pendingRollback;
  Completer<VideoQuality>? pendingQuality;
  bool remembered = false;
  @override
  ToolbarState toolbarState(int viewer) => (grant: grant, volume: volume);
  @override
  Future<VideoQuality> setQuality(int viewer, VideoQuality settings) async {
    qualityCalls++;
    qualities.add(settings);
    final pending = pendingQuality;
    pendingQuality = null;
    if (pending != null) return pending.future;
    if (qualityErrors.isNotEmpty) {
      throw CollaborationIssue(qualityErrors.removeAt(0));
    }
    return settings;
  }

  @override
  Future<Map<String, Object?>> remote(
    int viewer,
    String kind, {
    Map<String, Object?> fields = const {},
    bool remember = false,
  }) async {
    calls.add(kind);
    switch (kind) {
      case 'diagnostics':
        return const {
          'ok': {
            'media': {
              'source_size': {'width': 1920, 'height': 1080},
              'frame_size': {'width': 1920, 'height': 1080},
              'bitrate_ceiling_bps': 16000000,
            },
          },
        };
      case 'modes':
        return {
          'ok': {
            'current': slowMode.toJson(),
            'choices': [
              slowMode.toJson(),
              const PhysicalDisplayMode(1920, 1080, 60000).toJson(),
              fastMode.toJson(),
              const PhysicalDisplayMode(1280, 720, 60000).toJson(),
            ],
          },
        };
      case 'apply':
        return pendingApply == null
            ? modePreviewReply
            : await pendingApply!.future;
      case 'confirm':
        remembered = remember;
        return pendingConfirm == null
            ? const {'ok': {}}
            : await pendingConfirm!.future;
      case 'rollback':
        rolledBack.add(fields['token'] as int);
        return pendingRollback == null
            ? const {'ok': {}}
            : await pendingRollback!.future;
      default:
        throw StateError('Unexpected display operation $kind');
    }
  }
}
