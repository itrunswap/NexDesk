import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/connection/target_validator.dart';
import 'package:twinsill_desktop/ui/components/nd_components.dart';
import 'package:twinsill_desktop/lan/connection_password.dart';
import 'package:twinsill_desktop/main.dart';

void main() {
  testWidgets('keeps the sidebar and navigates to all M-UI1 pages', (
    tester,
  ) async {
    await tester.binding.setSurfaceSize(const Size(1100, 690));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    const channel = MethodChannel('dev.nexdesk/background');
    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(channel, (call) async {
      expect(call.method, 'appVersion');
      return '3.2.1';
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    await tester.pumpWidget(TwinsillApp(validator: _Targets()));
    await tester.pumpAndSettle();

    expect(find.text('v3.2.1'), findsOneWidget);
    expect(
      tester.getCenter(find.text('v3.2.1')).dx,
      lessThan(
        tester.getRect(find.byKey(const ValueKey('assist-local-card'))).left,
      ),
    );
    for (final (navigation, content) in [
      ('设备', '正在访问本机'),
      ('设置', '全局连接设置'),
      ('诊断与反馈', '导出本地诊断包'),
      ('文件传输', '拖文件到这里'),
      ('屏幕墙', '尚未打开远程桌面。'),
      ('远程协助', '允许连接本机'),
    ]) {
      await tester.tap(find.text(navigation).first);
      await tester.pumpAndSettle();
      expect(find.text(content), findsOneWidget);
    }
    await tester.binding.setSurfaceSize(const Size(300, 550));
    await tester.pumpAndSettle();
    expect(find.byTooltip('设置'), findsOneWidget);
  });

  testWidgets(
    'pastes and clears targets and connects with the password Enter key',
    (tester) async {
      String clipboard = ' 012 345 678\n';
      final messenger = tester.binding.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
        if (call.method == 'Clipboard.getData') return {'text': clipboard};
        return null;
      });
      addTearDown(
        () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
      );
      final validator = _Targets();
      await tester.pumpWidget(TwinsillApp(validator: validator));
      await tester.pumpAndSettle();
      final id = find.byKey(const ValueKey('assist-id'));
      final lan = find.byKey(const ValueKey('assist-ip'));
      final port = find.byKey(const ValueKey('assist-port'));
      final code = find.byKey(const ValueKey('assist-password'));
      final connect = find.byKey(const ValueKey('assist-connect'));
      expect(tester.widget<NdButton>(connect).onPressed, isNull);
      await tester.tap(find.byTooltip('粘贴'));
      await tester.pumpAndSettle();
      expect(tester.widget<TextField>(id).controller!.text, '012 345 678');
      expect(tester.widget<TextField>(id).focusNode!.hasFocus, isTrue);
      await tester.testTextInput.receiveAction(TextInputAction.next);
      await tester.pumpAndSettle();
      expect(tester.widget<TextField>(code).focusNode!.hasFocus, isTrue);
      await tester.enterText(code, 'Ab12Cd');
      await tester.pump();
      expect(validator.device, '012345678');
      await tester.testTextInput.receiveAction(TextInputAction.go);
      await tester.pumpAndSettle();
      expect(find.text('当前构建未加载远控核心。'), findsOneWidget);

      await tester.tap(find.text('局域网直连'));
      await tester.pumpAndSettle();
      clipboard = ' [fd00::20] ： 49313 ';
      await tester.tap(find.byTooltip('粘贴'));
      await tester.pumpAndSettle();
      expect(tester.widget<TextField>(lan).controller!.text, 'fd00::20');
      expect(tester.widget<TextField>(port).controller!.text, '49313');
      await tester.enterText(code, 'Ab12Cd');
      await tester.pump();
      expect(validator.endpoint, ('fd00::20', '49313'));
      await tester.tap(find.byTooltip('清空输入'));
      await tester.pumpAndSettle();
      expect(tester.widget<TextField>(lan).controller!.text, isEmpty);
      expect(tester.widget<NdButton>(connect).onPressed, isNull);
    },
  );

  testWidgets('allows checking the password and submitting it by keyboard', (
    tester,
  ) async {
    ConnectionPassword? result;
    await tester.pumpWidget(
      MaterialApp(
        home: Builder(
          builder: (context) => TextButton(
            onPressed: () async {
              result = await askConnectionPassword(
                context,
                target: '123456789',
                saved: false,
                offersCollaboration: true,
              );
            },
            child: const Text('打开密码输入'),
          ),
        ),
      ),
    );
    await tester.tap(find.text('打开密码输入'));
    await tester.pumpAndSettle();
    final field = find.byKey(const ValueKey('connection-password'));
    expect(tester.widget<TextField>(field).obscureText, isTrue);
    await tester.enterText(field, 'Ab12Cd');
    await tester.tap(find.byTooltip('显示输入的密码'));
    await tester.pumpAndSettle();
    expect(tester.widget<TextField>(field).obscureText, isFalse);
    await tester.tap(find.byTooltip('隐藏输入的密码'));
    await tester.pumpAndSettle();
    expect(tester.widget<TextField>(field).obscureText, isTrue);
    await tester.testTextInput.receiveAction(TextInputAction.go);
    await tester.pumpAndSettle();
    expect(result?.code, 'Ab12Cd');
  });
}

class _Targets implements TargetValidator {
  String? device;
  (String, String)? endpoint;

  @override
  int get defaultLanPort => 53980;

  @override
  TargetIssue? checkDeviceId(String id) {
    device = id;
    return RegExp(r'^[0-9]{9}$').hasMatch(id) ? null : TargetIssue.deviceId;
  }

  @override
  TargetIssue? checkLan(String address, String port) {
    endpoint = (address, port);
    return null;
  }
}
