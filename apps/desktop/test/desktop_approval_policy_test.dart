import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/connection/desktop_settings.dart';
import 'package:twinsill_desktop/connection/session_permissions.dart';
import 'package:twinsill_desktop/lan/connection_password.dart';
import 'package:twinsill_desktop/lan/host_controller.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/preview/native_preview.dart';
import 'package:twinsill_desktop/settings/settings_page.dart';
import 'package:twinsill_desktop/settings/workspace_preferences.dart';
import 'package:twinsill_desktop/ui/components/nd_components.dart';

void main() {
  test(
    'restores previous approval choices and preserves password approval',
    () {
      final legacy = const DesktopSettings().toJson()
        ..remove('approval_policy')
        ..['unattended'] = true;
      expect(
        DesktopSettings.fromJson(legacy).approvalPolicy,
        ApprovalPolicy.trustedDevices,
      );
      expect(
        DesktopSettings.fromJson(
          const DesktopSettings(approvalPolicy: ApprovalPolicy.password)
              .withLanListener(port: 53981)
              .toJson(),
        ).approvalPolicy,
        ApprovalPolicy.password,
      );

      final saved = ConnectionPassword.request(
        permissions: const DesktopPermissions(deviceAuthorization: true),
        offersCollaboration: true,
        stored: true,
      );
      expect(saved.stored, isTrue);
      expect(saved.remember, isTrue);
      expect(saved.code, isEmpty);
      expect(saved.control, isTrue);
      expect(saved.deviceAuthorization, isTrue);
    },
  );

  testWidgets('sharing distinguishes approval and trusted-only admission', (
    tester,
  ) async {
    final native = NativeDesktop.tryLoad(NativePreview.tryLoad());
    expect(native, isNotNull);
    final host = HostController(native!, defaultDirectory: '')..loading = false;
    addTearDown(host.dispose);
    await tester.binding.setSurfaceSize(const Size(1040, 770));
    addTearDown(() => tester.binding.setSurfaceSize(null));

    await tester.pumpWidget(_settings(host));
    await tester.tap(find.byKey(const ValueKey('settings-category-security')));
    await tester.pumpAndSettle();
    final selector = find.byWidgetPredicate(
      (widget) =>
          widget is NdSelect<ApprovalPolicy> &&
          widget.value == ApprovalPolicy.manual,
    );
    expect(selector, findsOneWidget);
    await tester.ensureVisible(selector);
    await tester.tap(selector);
    await tester.pumpAndSettle();
    expect(find.text(ApprovalPolicy.trustedDevices.label), findsWidgets);
    expect(find.text(ApprovalPolicy.trustedOnly.label), findsWidgets);
    expect(find.text(ApprovalPolicy.password.label), findsWidgets);
    await tester.tap(find.text(ApprovalPolicy.manual.label).last);
    await tester.pumpAndSettle();
    expect(find.text(ApprovalPolicy.manual.description), findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets(
    'edits a self-hosted draft while keeping the default service active',
    (tester) async {
      final native = NativeDesktop.tryLoad(NativePreview.tryLoad());
      expect(native, isNotNull);
      final host = HostController(
        native!,
        defaultDirectory: 'https://default.example.test',
      )..loading = false;
      addTearDown(host.dispose);
      await tester.binding.setSurfaceSize(const Size(800, 540));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(_settings(host));
      final selfHosted = _switch('使用自托管服务');
      final action = find.widgetWithText(NdButton, '确认');
      await tester.ensureVisible(selfHosted);
      await tester.tap(selfHosted);
      await tester.pumpAndSettle();
      expect(find.text('自托管 ID 服务'), findsOneWidget);
      await tester.tap(find.widgetWithText(NdButton, '取消').last);
      await tester.pumpAndSettle();
      expect(tester.widget<NdSwitch>(selfHosted).value, isFalse);

      await tester.tap(find.text('编辑自托管地址'));
      await tester.pumpAndSettle();
      final server = find.byKey(const ValueKey('directory-server'));
      final port = find.descendant(
        of: find.byWidgetPredicate(
          (widget) => widget is NdInput && widget.label == '信令 HTTPS 端口',
        ),
        matching: find.byType(TextField),
      );
      await tester.enterText(server, 'http://127.0.0.1');
      await tester.enterText(port, '65536');
      await tester.tap(action);
      await tester.pumpAndSettle();
      expect(find.text('请输入有效的服务器地址和端口。'), findsOneWidget);
      await tester.enterText(port, '8443');
      await tester.tap(action);
      await tester.pumpAndSettle();
      expect(find.text('https://default.example.test'), findsOneWidget);
      await tester.tap(selfHosted);
      await tester.pumpAndSettle();
      expect(find.text('http://127.0.0.1:8443'), findsOneWidget);
      await tester.tap(find.text('编辑自托管地址'));
      await tester.pumpAndSettle();
      expect(
        tester.widget<TextField>(server).controller!.text,
        'http://127.0.0.1',
      );
      expect(tester.widget<TextField>(port).controller!.text, '8443');
      await tester.tap(find.widgetWithText(NdButton, '取消').last);
      await tester.pumpAndSettle();

      final forceRelay = _switch('仅通过 TURN 中继');
      await tester.ensureVisible(forceRelay);
      await tester.tap(forceRelay);
      await tester.pumpAndSettle();
      await tester.tap(
        find.byKey(const ValueKey('settings-category-security')),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('settings-category-network')));
      await tester.pumpAndSettle();
      expect(tester.widget<NdSwitch>(forceRelay).value, isTrue);
      expect(host.settings.forceRelay, isFalse);
      expect(host.settings.useSelfHosted, isFalse);
      expect(tester.takeException(), isNull);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );
}

Finder _switch(String label) => find.byWidgetPredicate(
  (widget) => widget is NdSwitch && widget.label == label,
);

Widget _settings(HostController host) {
  var category = SettingsCategory.network;
  return MaterialApp(
    home: Scaffold(
      body: StatefulBuilder(
        builder: (_, setState) => SettingsPage(
          category: category,
          onCategory: (value) => setState(() => category = value),
          host: host,
          preferences: const WorkspacePreferences(),
          saving: false,
          onSave: (_) async {},
          onReceiverChanged: (_) async {},
          onResetPresets: () {},
          onSaveProxy: (_, _) async => false,
          onTemporaryPassword: () {},
        ),
      ),
    ),
  );
}
