import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/connection/desktop_settings.dart';
import 'package:twinsill_desktop/ui/components/nd_components.dart';
import 'package:twinsill_desktop/connection/directory_origin.dart';
import 'package:twinsill_desktop/connection/session_permissions.dart';
import 'package:twinsill_desktop/connection/video_quality.dart';
import 'package:twinsill_desktop/connection/video_quality_fields.dart';
import 'package:twinsill_desktop/lan/connection_approval_dialog.dart';
import 'package:twinsill_desktop/lan/connection_password.dart';
import 'package:twinsill_desktop/lan/host_controller.dart';

void main() {
  test(
    'uses the external HTTPS origin and accepts loopback for development',
    () {
      expect(
        directoryOriginFromFields('Desk.Example.Test', ''),
        'https://desk.example.test',
      );
      expect(
        directoryOriginFromFields('https://desk.example.test:9443/', ''),
        'https://desk.example.test:9443',
      );
      expect(
        directoryOriginFromFields('https://desk.example.test:9443', '443'),
        isNull,
      );
      expect(
        directoryOriginFromFields('[fd00::4]', '9443'),
        'https://[fd00::4]:9443',
      );
      expect(
        directoryOriginFromFields('http://127.0.0.1', '54000'),
        'http://127.0.0.1:54000',
      );
      expect(directoryOriginFromFields('http://192.168.0.22', ''), isNull);
      expect(
        directoryOriginFromFields('desk.example.test/private', ''),
        isNull,
      );
      expect(directoryOriginFromFields('desk.example.test', '65536'), isNull);
      const profile = DesktopSettings(
        useSelfHosted: true,
        directory: 'https://private.example.test',
      );
      final restored = DesktopSettings.fromJson(profile.toJson());
      expect(
        restored.activeDirectory('https://default.example.test'),
        profile.directory,
      );
    },
  );

  test('permission defaults are compatible with earlier desktop settings', () {
    const settings = DesktopSettings(
      permissions: DesktopPermissions(
        outgoing: SessionPermissions.full,
        incoming: SessionPermissions.viewing,
        deviceAuthorization: true,
      ),
    );
    final restored = DesktopSettings.fromJson(
      settings.withLanListener(port: 55000).toJson(),
    );
    expect(restored.permissions.outgoing.effectiveCapabilities, 63);
    expect(restored.permissions.incoming.control, isFalse);
    expect(restored.permissions.incoming.effectiveCapabilities, 1);
    expect(restored.permissions.deviceAuthorization, isTrue);
    final old = DesktopSettings.fromJson(
      settings.toJson()..remove('permissions'),
    );
    expect(old.permissions.outgoing.effectiveCapabilities, 51);
    final saved = DesktopPermissions.fromJson({'request_capabilities': 35});
    expect(saved.outgoing.effectiveCapabilities, 35);
    expect(old.permissions.incoming.effectiveCapabilities, 63);
  });

  test('video preferences survive unrelated settings changes', () {
    const settings = DesktopSettings(
      quality: 'clear',
      fps: 24,
      streamResolution: StreamResolution.uhd,
      maxVideoMbps: 32,
      videoCodec: DesktopVideoCodec.av1,
      softwareEncoding: true,
    );
    final restored = DesktopSettings.fromJson(
      settings.withLanListener(port: 55000).toJson(),
    );
    expect(restored.videoQuality.toJson(), {
      'preset': 'clear',
      'fps': 24,
      'resolution': 'uhd',
      'max_mbps': 32,
    });
    expect(restored.videoCodec, DesktopVideoCodec.av1);
    expect(restored.softwareEncoding, isTrue);
    final old = DesktopSettings.fromJson(settings.toJson()..remove('video'));
    expect(old.videoQuality.toJson(), {'preset': 'clear', 'fps': 24});
  });

  testWidgets(
    'selects a quality preset and overrides limits on a narrow form',
    (tester) async {
      var quality = const VideoQuality();
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: Center(
              child: SizedBox(
                width: 280,
                child: StatefulBuilder(
                  builder: (context, setState) => VideoQualityFields(
                    value: quality,
                    onChanged: (selected) => setState(() => quality = selected),
                  ),
                ),
              ),
            ),
          ),
        ),
      );

      Future<void> choose(String initial, String next) async {
        await tester.tap(find.text(initial));
        await tester.pumpAndSettle();
        await tester.tap(find.text(next).last);
        await tester.pumpAndSettle();
      }

      await choose('自动', '文字清晰');
      expect(quality.resolution, StreamResolution.native);
      expect(quality.fps, 30);
      await choose('按远端尺寸', '2160p · 4K');
      await choose('30 FPS', '10 FPS');
      await choose('自动按画质模式', '32 Mbps');
      expect(quality.toJson(), {
        'preset': 'clear',
        'fps': 10,
        'resolution': 'uhd',
        'max_mbps': 32,
      });
      expect(tester.takeException(), isNull);
    },
  );

  test(
    'extracts the remote port without confusing an IPv6 component with a port',
    () {
      const defaultPort = 53980;
      expect(
        LanTarget.fromInput('192.168.1.20', defaultPort).endpoint,
        '192.168.1.20:53980',
      );
      expect(
        LanTarget.fromInput('192.168.1.20:54001', defaultPort).port,
        '54001',
      );
      expect(
        LanTarget.fromInput('fd22::1', defaultPort).endpoint,
        '[fd22::1]:53980',
      );
      expect(
        LanTarget.fromInput('[fd22::1]:54001', defaultPort).address,
        'fd22::1',
      );
    },
  );

  testWidgets(
    'the password prompt uses the saved profile without a permissions checklist',
    (tester) async {
      ConnectionPassword? result;
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: Builder(
              builder: (context) => TextButton(
                onPressed: () async {
                  result = await askConnectionPassword(
                    context,
                    target: '012345678',
                    saved: false,
                    offersCollaboration: true,
                    permissions: const DesktopPermissions(
                      outgoing: SessionPermissions.full,
                      deviceAuthorization: true,
                    ),
                  );
                },
                child: const Text('连接'),
              ),
            ),
          ),
        ),
      );
      await tester.tap(find.text('连接'));
      await tester.pumpAndSettle();
      final input = find.byKey(const ValueKey('connection-password'));
      final confirm = find.widgetWithText(NdButton, '确认连接');
      expect(tester.widget<TextField>(input).obscureText, isTrue);
      expect(tester.widget<NdButton>(confirm).onPressed, isNull);
      await tester.enterText(input, 'a12B90');
      await tester.pump();
      expect(tester.widget<NdButton>(confirm).onPressed, isNotNull);
      await tester.tap(find.text('记住密码'));
      expect(find.byType(NdCheckbox), findsOneWidget);
      expect(find.text('连接选项'), findsNothing);
      await tester.pump();
      await tester.tap(confirm);
      await tester.pumpAndSettle();
      expect(result?.code, 'a12B90');
      expect(result?.remember, isTrue);
      expect(result?.deviceAuthorization, isTrue);
      expect(result?.capabilities, 63);
    },
  );

  testWidgets(
    'host approval summarizes permissions and offers a view-only fallback',
    (tester) async {
      (String, int, bool)? decision;
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: ConnectionApprovalDialog(
              request: const HostRequest(
                1,
                '192.168.1.20',
                true,
                true,
                63,
                false,
                null,
              ),
              onDecision: (mode, bits, remember) =>
                  decision = (mode, bits, remember),
            ),
          ),
        ),
      );
      expect(find.byType(NdCheckbox), findsNothing);
      expect(find.textContaining('键鼠控制、系统声音'), findsOneWidget);
      await tester.tap(find.text('允许控制'));
      expect(decision, ('control', 63, false));
      await tester.tap(find.text('仅观看'));
      expect(decision, ('view', 1, false));
    },
  );

  testWidgets('a Shell request has its own approval action', (tester) async {
    (String, int, bool)? decision;
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ConnectionApprovalDialog(
            request: const HostRequest(
              2,
              '192.168.1.20',
              false,
              true,
              66,
              true,
              'test-controller',
            ),
            onDecision: (mode, bits, remember) =>
                decision = (mode, bits, remember),
          ),
        ),
      ),
    );
    expect(find.text('信任此设备 30 天'), findsNothing);
    await tester.tap(find.text('允许 Shell'));
    expect(decision, ('view', 64, false));
  });
}
