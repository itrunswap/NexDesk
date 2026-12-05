import '../connection/video_quality.dart';
import '../lan/native_collaboration.dart';
import '../lan/native_desktop.dart';
import '../lan/remote_surface.dart';
import '../lan/session_window.dart';
import '../preview/native_preview.dart';
import '../settings/workspace_preferences.dart';

/// State and operations owned by the active viewer, in either Flutter engine.
abstract interface class SessionDisplayController {
  SessionWindowLaunch get launch;
  int get viewer;
  DesktopInfo get info;
  PreviewState get frames;
  WorkspacePreferences get preferences;
  NativeCollaboration? get collaboration;
  bool get ready;
  bool get displayAvailable;
  bool get switchingDisplay;
  bool get canControl;
  int get volume;
  Future<void> setVolume(int level, {bool remember = true});
  bool allows(CollaborationCapability capability);
  bool get changingQuality;
  VideoQuality get preferredQuality;
  VideoQuality? get appliedQuality;
  SurfaceScale get scale;
  int? get zoomPercent;
  SurfaceMeasurements get measurements;
  bool setSharpness(int percent);
  Future<bool> setRenderingAcceleration(bool enabled);
  bool get liftShadows;
  bool get quickDisplays;
  void setQuickDisplays(bool value);
  bool get showMediaStatus;
  void setMediaStatusVisible(bool value);
  void setScale(SurfaceScale scale, {int? percent});
  void setLiftShadows(bool value);
  void selectDisplay(String id);
  void release();
  Future<VideoQuality> changeQuality(VideoQuality value);
}

extension SessionDisplayMetrics on SessionDisplayController {
  String get engineLabel => switch (info.transportEngine) {
    'native-udp-v1' => 'Native UDP',
    'webrtc' => 'WebRTC',
    _ => '—',
  };

  String? get codecLabel => switch (info.videoCodec?.toLowerCase()) {
    'video/h264' => 'H.264',
    'video/h265' => info.chroma444 ? 'HEVC 4:4:4' : 'HEVC',
    'video/vp8' => 'VP8',
    'video/vp9' => 'VP9',
    'video/av1' => 'AV1',
    _ => null,
  };

  String get frameRateLabel =>
      '${(ready ? info.decodeFps?.round() : null) ?? '—'} fps';
  String get latencyLabel =>
      '${(ready ? info.rttMs?.round() : null) ?? '—'} ms';
  String get timing => '$frameRateLabel · $latencyLabel';

  String get receivedSummary {
    final size = ready && frames.width > 0 && frames.height > 0
        ? '${frames.width}×${frames.height}'
        : '—';
    final route = switch (info.route) {
      'relay' => '中继',
      'direct' => '直连',
      _ when ready && launch.origin == null => '直连',
      _ => '—',
    };
    return '实收 $size · $timing · $route';
  }
}

enum DisplayPreference {
  hardwareEncoder('hardware_encoder', '硬编优先', true),
  acceleratedRendering('accelerated_rendering', '渲染加速', true),
  sharpness('sharpness', '锐化调整', 100);

  const DisplayPreference(this.key, this.label, this.fallback);
  final String key, label;
  final Object fallback;

  bool accepts(Object? value) => this == sharpness
      ? value is int && value >= 0 && value <= 300 && value % 10 == 0
      : value is bool;

  Object read(WorkspacePreferences prefs, bool softwareEncoding) =>
      this == hardwareEncoder
      ? !softwareEncoding
      : prefs.get<Object>(key) ?? fallback;
}
