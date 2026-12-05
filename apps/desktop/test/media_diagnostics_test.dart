import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/lan/media_diagnostics.dart';
import 'package:twinsill_desktop/lan/native_collaboration.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/lan/remote_surface.dart';
import 'package:twinsill_desktop/lan/session_tools.dart';
import 'package:twinsill_desktop/preview/native_preview.dart';
import 'package:twinsill_desktop/session/session_display_controller.dart';
import 'package:twinsill_desktop/session/session_media_status.dart';

void main() {
  test('exports the transport engine from session media', () {
    final report = SessionMediaReport.fromNative({
      'transport_engine': 'webrtc',
      'session': {
        'media': {
          'transport_engine': 'native-udp-v1',
          'fec_recovered_shards': 7,
        },
      },
    }, ended: false);

    expect(report?.toJson(), {
      'ended': false,
      'transport_engine': 'native-udp-v1',
      'fec_recovered_shards': 7,
    });
  });

  test('supports the legacy export field and filters unknown engines', () {
    final report = SessionMediaReport.fromNative({
      'transport_engine': 'webrtc',
      'session': {'media': {}},
    }, ended: true);

    expect(report?.toJson(), {'ended': true, 'transport_engine': 'webrtc'});
    expect(
      SessionMediaReport.fromNative({
        'transport_engine': 'unrecognized',
        'session': {
          'media': {'transport_engine': 'unrecognized'},
        },
      }, ended: false),
      isNull,
    );
  });

  test('exports only known Native UDP fallback reasons for WebRTC', () {
    Map<String, Object?>? report(String engine, String reason) =>
        SessionMediaReport.fromNative({
          'transport_engine': engine,
          'native_fallback_reason': reason,
          'native_diagnostic': {'code': 'ice_send', 'detail': 'private detail'},
          'session': {'media': {}},
        }, ended: false)?.toJson();

    expect(report('webrtc', 'ice_timeout'), {
      'ended': false,
      'transport_engine': 'webrtc',
      'native_fallback_reason': 'ice_timeout',
    });
    expect(report('webrtc', 'opaque error details'), {
      'ended': false,
      'transport_engine': 'webrtc',
    });
    expect(report('native-udp-v1', 'ice_timeout'), {
      'ended': false,
      'transport_engine': 'native-udp-v1',
    });
  });

  testWidgets('connection statistics shows the Native UDP fallback cause', (
    tester,
  ) async {
    final session = _DiagnosticSession();
    await tester.pumpWidget(
      MaterialApp(
        home: Builder(
          builder: (context) => TextButton(
            onPressed: SessionToolActions(context, session).diagnostics,
            child: const Text('统计'),
          ),
        ),
      ),
    );
    await tester.tap(find.text('统计'));
    await tester.pumpAndSettle();
    expect(find.text('传输引擎  WebRTC'), findsOneWidget);
    expect(find.text('Native UDP 回退原因  等待首帧超时'), findsOneWidget);
    expect(
      find.text('最近 Native UDP 诊断  ice_receive_closed · buffer: closed'),
      findsOneWidget,
    );
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('connection statistics shows the decoded BT.709 full range', (
    tester,
  ) async {
    final session = _DiagnosticSession(fullRange: true);
    await tester.pumpWidget(
      MaterialApp(
        home: Builder(
          builder: (context) => TextButton(
            onPressed: SessionToolActions(context, session).diagnostics,
            child: const Text('统计'),
          ),
        ),
      ),
    );
    await tester.tap(find.text('统计'));
    await tester.pumpAndSettle();
    expect(find.text('传输引擎  Native UDP · FEC'), findsOneWidget);
    expect(find.text('解码帧颜色  NV12 · BT.709 Full (0–255)'), findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('the HUD shows and updates the Native UDP FEC count', (
    tester,
  ) async {
    final start = DesktopInfo.fromJson({
      'transport_engine': 'native-udp-v1',
      'fec_recovered_shards': 0,
    });
    final updated = DesktopInfo.fromJson({
      'transport_engine': 'native-udp-v1',
      'fec_recovered_shards': 7,
    });
    expect(start.matches(updated), isFalse);

    Future<void> show(DesktopInfo info) => tester.pumpWidget(
      MaterialApp(home: SessionMediaStatus(session: _MediaSession(info))),
    );

    await show(start);
    expect(find.textContaining('FEC 恢复 0'), findsOneWidget);
    await show(updated);
    expect(find.textContaining('FEC 恢复 7'), findsOneWidget);
    await show(const DesktopInfo(transportEngine: 'webrtc'));
    expect(find.textContaining('FEC 恢复'), findsNothing);
  });

  testWidgets('the HUD follows the actual codec after a Native UDP fallback', (
    tester,
  ) async {
    for (final (mime, profile, hardware, label) in [
      ('video/H265', null, true, 'HEVC 硬编'),
      ('video/AV1', null, true, 'AV1 硬编'),
      ('video/H264', 100, false, 'H.264 High 软编'),
    ]) {
      final info = DesktopInfo.fromJson({
        'transport_engine': 'native-udp-v1',
        'route': 'direct',
        'video_codec': mime,
        'desktop': {'h264_profile_idc': profile, 'hardware_encoding': hardware},
      });
      await tester.pumpWidget(
        MaterialApp(home: SessionMediaStatus(session: _MediaSession(info))),
      );
      expect(find.textContaining(label), findsOneWidget);
      expect(find.textContaining('UDP·FEC 直连'), findsOneWidget);
    }
  });

  testWidgets('the HUD and statistics identify actual true color GPU frames', (
    tester,
  ) async {
    final active = DesktopInfo.fromJson({
      'video_codec': 'video/H265',
      'chroma_444': true,
      'chroma_444_available': true,
      'render_backend': 'gpu_native',
    });
    expect(
      active.matches(const DesktopInfo(videoCodec: 'video/H265')),
      isFalse,
    );
    await tester.pumpWidget(
      MaterialApp(home: SessionMediaStatus(session: _MediaSession(active))),
    );
    expect(
      find.textContaining('HEVC 4:4:4 硬编 · BT.709 全色域 · GPU 纹理直出'),
      findsOneWidget,
    );
    final session = _DiagnosticSession(fullRange: true, chroma444: true);
    await tester.pumpWidget(
      MaterialApp(
        home: Builder(
          builder: (context) => TextButton(
            onPressed: SessionToolActions(context, session).diagnostics,
            child: const Text('统计'),
          ),
        ),
      ),
    );
    await tester.tap(find.text('统计'));
    await tester.pumpAndSettle();
    expect(find.text('视频格式  HEVC 4:4:4 硬编'), findsOneWidget);
    expect(find.text('渲染路径  GPU 纹理直出'), findsOneWidget);
    expect(find.textContaining('BT.709 全色域'), findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
  });
}

class _MediaSession extends Fake implements SessionDisplayController {
  _MediaSession(this.info);

  @override
  final DesktopInfo info;

  @override
  final frames = const PreviewState(status: 2, width: 1920, height: 1080);
}

class _DiagnosticSession extends Fake implements SessionDisplayController {
  _DiagnosticSession({bool fullRange = false, bool chroma444 = false})
    : collaboration = _DiagnosticBackend(fullRange, chroma444);

  @override
  final NativeCollaboration collaboration;
  @override
  final displayAvailable = true;
  @override
  final measurements = SurfaceMeasurements();
  @override
  final viewer = 1;
  @override
  void release() {}
}

class _DiagnosticBackend extends Fake implements NativeCollaboration {
  _DiagnosticBackend(this.fullRange, this.chroma444);

  final bool fullRange;
  final bool chroma444;

  @override
  Map<String, Object?> inspect(int viewer) => {
    'transport_engine': fullRange ? 'native-udp-v1' : 'webrtc',
    if (chroma444) 'render_backend': 'gpu_native',
    if (!fullRange) 'native_fallback_reason': 'first_frame_timeout',
    if (!fullRange)
      'native_diagnostic': {
        'code': 'ice_receive_closed',
        'detail': 'buffer: closed',
      },
    'session': {
      'media': {
        if (chroma444) ...{
          'chroma_444': true,
          'color_conversion': 'YUV 4:4:4 · BT.709 全色域',
        } else if (fullRange)
          'color_conversion': 'NV12 · BT.709 Full (0–255)',
      },
    },
  };

  @override
  Future<Map<String, Object?>> remote(
    int viewer,
    String kind, {
    Map<String, Object?> fields = const {},
    bool remember = false,
  }) async => const {};
}
