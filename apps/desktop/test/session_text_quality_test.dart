import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/connection/video_quality.dart';
import 'package:twinsill_desktop/lan/remote_surface.dart';
import 'package:twinsill_desktop/lan/media_diagnostics.dart';

void main() {
  test('QP uses the latest interval and resets on stream changes', () {
    final meter = VideoQuantizer();
    double? sample(String codec, int count, int qp) => meter.sample({
      'video_codec': codec,
      'video_frames': count,
      'qp_sum': qp,
    });
    expect(sample('H264', 10, 220), isNull);
    expect(sample('H264', 15, 350), 26);
    expect(sample('H264', 15, 350), isNull);
    expect(sample('VP8', 16, 376), isNull);
    expect(sample('VP8', 1, 3), isNull);
    expect(meter.sample({}), isNull);
    expect(sample('VP8', 4, 29), isNull);
  });
  testWidgets(
    'Retina presentation reaches the native texture and reuses a static frame on a tone change',
    (tester) async {
      tester.view.devicePixelRatio = 2;
      tester.view.physicalSize = const Size(2880, 1566);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final calls = <Map<Object?, Object?>>[];
      const channel = MethodChannel('dev.nexdesk/m1_texture');
      final messenger = tester.binding.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(channel, (call) async {
        expect(call.method, 'presentation');
        calls.add(call.arguments as Map<Object?, Object?>);
        return true;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final focus = FocusNode();
      addTearDown(focus.dispose);
      final metrics = SurfaceMeasurements();
      Future<void> show(SurfaceScale scale, bool lift) async {
        await tester.pumpWidget(
          MaterialApp(
            home: RemoteSurface(
              viewer: 9,
              texture: 3,
              frameWidth: 1920,
              frameHeight: 1080,
              generation: 1,
              focus: focus,
              canInput: false,
              scale: scale,
              measurements: metrics,
              liftShadows: lift,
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
        await tester.pumpAndSettle();
      }

      await show(SurfaceScale.fit, false);
      expect(calls.single, {
        'texture': 3,
        'sourceWidth': 1920,
        'sourceHeight': 1080,
        'targetWidth': 2784,
        'targetHeight': 1566,
        'liftShadows': false,
      });
      expect(
        tester.widget<Texture>(find.byType(Texture)).filterQuality,
        FilterQuality.low,
      );
      await show(SurfaceScale.fit, false);
      expect(calls, hasLength(1));
      await show(SurfaceScale.fit, true);
      expect(calls.last['liftShadows'], true);
      await show(SurfaceScale.original, true);
      expect(metrics.latest?.viewport, const Size(2880, 1566));
      expect(metrics.latest?.drawn, const Size(1920, 1080));
      expect(metrics.latest?.scale, 1);
      expect(calls.last['targetWidth'], 0);
      expect(
        tester.widget<Texture>(find.byType(Texture)).filterQuality,
        FilterQuality.none,
      );
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );

  testWidgets(
    'the displayed video texture is aligned to physical pixels at fractional DPI',
    (tester) async {
      tester.view.devicePixelRatio = 1.25;
      tester.view.physicalSize = const Size(1937, 1091);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final focus = FocusNode();
      addTearDown(focus.dispose);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: RemoteSurface(
              viewer: 1,
              texture: 1,
              frameWidth: 1920,
              frameHeight: 1080,
              generation: 1,
              focus: focus,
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
        ),
      );
      final surface = find.byType(Texture);
      expect(tester.widget<Texture>(surface).filterQuality, FilterQuality.none);
      expect(tester.getSize(surface) * 1.25, const Size(1920, 1080));
      final origin = tester.getTopLeft(surface) * 1.25;
      expect(origin.dx, closeTo(origin.dx.round(), 0.00001));
      expect(origin.dy, closeTo(origin.dy.round(), 0.00001));
      expect(origin.dx, closeTo(8.5, 0.50001));
      expect(origin.dy, closeTo(5.5, 0.50001));
    },
  );

  test(
    'a 1080p frame on a 2x Retina keeps its physical size or fills the window',
    () {
      const frame = Size(1920, 1080), viewport = Size(1440, 783);
      final original = remoteFrameLayout(
        viewport,
        frame,
        SurfaceScale.original,
        2,
      );
      final fit = remoteFrameLayout(viewport, frame, SurfaceScale.fit, 2);
      expect(original.size, const Size(960, 540));
      expect(fit.size, const Size(1392, 783));
      expect(fit.physicalScale, closeTo(1.45, 0.00001));
    },
  );

  test('fit snaps slight enlargements to physical pixels and never crops the desktop', () {
    const frame = Size(1920, 1080);
    for (final ratio in [1.0, 1.25, 1.5, 2.0]) {
      for (final scale in [1.0, 1.009, 1.019, 2.03]) {
        final r = remoteFrameLayout(
          frame * (scale / ratio),
          frame,
          SurfaceScale.fit,
          ratio,
        );
        expect(r.physicalScale, scale.floorToDouble());
        expect(r.filter, FilterQuality.none);
        expect(r.size.width * ratio, closeTo(1920 * r.physicalScale, 0.001));
      }
      final small = remoteFrameLayout(
        frame * (.99 / ratio),
        frame,
        SurfaceScale.fit,
        ratio,
      );
      expect(small.physicalScale, closeTo(.99, .00001));
      expect(small.filter, FilterQuality.high);
      final half = remoteFrameLayout(
        frame * (.4 / ratio),
        frame,
        SurfaceScale.fit,
        ratio,
      );
      expect(half.filter, FilterQuality.medium);
      final native = remoteFrameLayout(
        const Size(500, 350),
        frame,
        SurfaceScale.original,
        ratio,
      );
      expect(native.physicalScale, 1);
      expect(native.size * ratio, frame);
    }
    expect(StreamResolution.fullHd.limits(1080, 1920), isFalse);
    expect(StreamResolution.fullHd.limits(1440, 2560), isTrue);
    expect(StreamResolution.native.limits(3840, 2160), isFalse);
  });
}
