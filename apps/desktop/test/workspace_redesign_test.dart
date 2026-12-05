import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/assist/assist_page.dart';
import 'package:twinsill_desktop/connection/desktop_settings.dart';
import 'package:twinsill_desktop/connection/target_validator.dart';
import 'package:twinsill_desktop/lan/host_controller.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/preview/native_preview.dart';
import 'package:twinsill_desktop/settings/feedback_page.dart';
import 'package:twinsill_desktop/settings/settings_page.dart';
import 'package:twinsill_desktop/settings/workspace_preferences.dart';
import 'package:twinsill_desktop/ui/nexdesk_theme.dart';
import 'package:twinsill_desktop/ui/components/nd_components.dart';

void main() {
  testWidgets(
    'typing an endpoint keeps the caret until the address is committed',
    (tester) async {
      await tester.binding.setSurfaceSize(const Size(1120, 760));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      AssistTarget? connected;
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: AssistPage(
              validator: RustTargetValidator.tryLoad(),
              host: null,
              connecting: false,
              active: true,
              onConnect: (target) async => connected = target,
              onReceiverChanged: (_) async {},
              onSettings: () {},
            ),
          ),
        ),
      );
      await tester.tap(find.text('局域网直连'));
      await tester.pumpAndSettle();
      final address = find.byKey(const ValueKey('assist-ip'));
      final port = find.byKey(const ValueKey('assist-port'));
      TextEditingController controller(Finder field) =>
          tester.widget<TextField>(field).controller!;
      await tester.enterText(address, '192.168.1.10');
      for (final character in ':54321'.split('')) {
        final text = controller(address).text + character;
        tester.testTextInput.updateEditingValue(
          TextEditingValue(
            text: text,
            selection: TextSelection.collapsed(offset: text.length),
          ),
        );
        await tester.pump();
        expect(controller(address).text, text);
        expect(controller(address).selection.extentOffset, text.length);
        expect(controller(port).text, '53980');
      }
      await tester.testTextInput.receiveAction(TextInputAction.next);
      await tester.pump();
      expect(controller(address).text, '192.168.1.10');
      expect(controller(port).text, '54321');
      final password = find.byKey(const ValueKey('assist-password'));
      await tester.enterText(password, 'Ab12Cd');
      await tester.enterText(address, '[fd00::12]:65536');
      await tester.tap(password);
      await tester.pump();
      final connect = find.byKey(const ValueKey('assist-connect'));
      expect(tester.widget<NdButton>(connect).onPressed, isNull);
      await tester.enterText(address, '[fd00::12]：54322');
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('assist-remember')));
      await tester.tap(connect);
      await tester.pump();
      expect(connected?.address, 'fd00::12');
      expect(connected?.port, '54322');
      expect(connected?.remember, isFalse);
    },
  );

  testWidgets(
    'network settings retain, replace and clear proxy credentials with save feedback',
    (tester) async {
      await tester.binding.setSurfaceSize(const Size(1100, 900));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      final passwords = <String?>[];
      var succeeds = true;
      var prefs = const WorkspacePreferences({
        'proxy': {
          'enabled': true,
          'host': 'proxy.example.test',
          'port': 1080,
          'username': 'fixture',
        },
      });
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StatefulBuilder(
              builder: (context, update) => _settingsPage(
                SettingsCategory.network,
                prefs,
                onSaveProxy: (config, password) async {
                  expect(config.containsKey('password'), isFalse);
                  passwords.add(password);
                  if (succeeds) {
                    update(() => prefs = prefs.withValue('proxy', config));
                  }
                  return succeeds;
                },
              ),
            ),
          ),
        ),
      );
      final save = find.widgetWithText(NdButton, '保存代理配置');
      final password = find.byWidgetPredicate(
        (w) => w is TextField && w.obscureText,
      );
      await tester.ensureVisible(save);
      await tester.tap(save);
      await tester.pumpAndSettle();
      expect(passwords, [null]);
      expect(find.text('代理配置已保存。'), findsOneWidget);
      await tester.pump(const Duration(seconds: 5));
      await tester.pumpAndSettle();
      await tester.enterText(password, 'fixture-proxy-secret');
      succeeds = false;
      await tester.tap(save);
      await tester.pumpAndSettle();
      expect(find.text('无法保存代理设置或访问系统凭据库。'), findsOneWidget);
      expect(
        tester.widget<TextField>(password).controller!.text,
        'fixture-proxy-secret',
      );
      succeeds = true;
      await tester.tap(save);
      await tester.pumpAndSettle();
      expect(tester.widget<TextField>(password).controller!.text, isEmpty);
      await tester.pump(const Duration(seconds: 5));
      await tester.pumpAndSettle();
      final proxyToggle = find.byWidgetPredicate(
        (w) => w is NdSwitch && w.label == '开启网络代理',
      );
      await tester.ensureVisible(proxyToggle);
      await tester.tap(proxyToggle);
      await tester.pump();
      await tester.ensureVisible(find.text('清除该账号保存的代理密码'));
      await tester.tap(find.text('清除该账号保存的代理密码'));
      await tester.pump();
      await tester.ensureVisible(save);
      await tester.tap(save);
      await tester.pumpAndSettle();
      expect(passwords, [
        null,
        'fixture-proxy-secret',
        'fixture-proxy-secret',
        '',
      ]);
      expect(find.text('代理配置已保存，已清除该账号的代理密码。'), findsOneWidget);
      expect(prefs.get<Map>('proxy')?['enabled'], isFalse);
    },
  );

  testWidgets(
    'trusted-only switches off terminal requests without restoring them implicitly',
    (tester) async {
      final native = NativeDesktop.tryLoad(NativePreview.tryLoad())!;
      final host = HostController(native, defaultDirectory: '')
        ..loading = false
        ..settings = const DesktopSettings(allowShell: true);
      addTearDown(host.dispose);
      await tester.binding.setSurfaceSize(const Size(1100, 980));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StatefulBuilder(
              builder: (context, update) => _settingsPage(
                SettingsCategory.security,
                const WorkspacePreferences(),
                host: host,
                onReceiverChanged: (settings) async =>
                    update(() => host.settings = settings),
              ),
            ),
          ),
        ),
      );
      final shell = find.byWidgetPredicate(
        (w) => w is NdSwitch && w.label == '允许远程终端（PTY）',
      );
      expect(tester.widget<NdSwitch>(shell).value, isTrue);
      await tester.tap(find.text(ApprovalPolicy.manual.label));
      await tester.pumpAndSettle();
      await tester.tap(find.text(ApprovalPolicy.trustedOnly.label).last);
      await tester.pumpAndSettle();
      expect(host.settings.allowShell, isFalse);
      expect(tester.widget<NdSwitch>(shell).onChanged, isNull);
      await tester.tap(find.text(ApprovalPolicy.trustedOnly.label));
      await tester.pumpAndSettle();
      await tester.tap(find.text(ApprovalPolicy.manual.label).last);
      await tester.pumpAndSettle();
      expect(tester.widget<NdSwitch>(shell).onChanged, isNotNull);
      expect(tester.widget<NdSwitch>(shell).value, isFalse);
    },
  );

  testWidgets(
    'shortcut recorder rejects duplicate chords and saves a new one',
    (tester) async {
      var prefs = const WorkspacePreferences();
      await tester.binding.setSurfaceSize(const Size(1050, 720));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StatefulBuilder(
              builder: (context, update) => _settingsPage(
                SettingsCategory.input,
                prefs,
                onSave: (next) async => update(() => prefs = next),
              ),
            ),
          ),
        ),
      );
      final shortcut = find.widgetWithText(NdButton, 'Ctrl + Alt + W');
      await tester.ensureVisible(shortcut);
      await tester.tap(shortcut);
      await tester.pumpAndSettle();
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.altLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyF);
      await tester.pump();
      expect(find.text('该组合键已用于其他操作。'), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.altLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      await tester.pumpAndSettle();
      expect(find.byType(NdModal), findsNothing);
      expect(
        WorkspacePreferences.fromJson(prefs.toJson())
            .shortcut(SessionShortcut.wall)
            .label,
        'Ctrl + Alt + J',
      );
    },
  );
  testWidgets('masks credentials and only reveals them by request', (
    tester,
  ) async {
    final native = NativeDesktop.tryLoad(NativePreview.tryLoad());
    expect(native, isNotNull);
    final host = HostController(native!, defaultDirectory: '')
      ..loading = false
      ..directoryDevice = '482071357'
      ..directoryCode = 'Ko9dQ7'
      ..endpoint = '192.168.2.105:53980'
      ..code = 't7EdJ8';
    addTearDown(host.dispose);
    await tester.binding.setSurfaceSize(const Size(1050, 650));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    String? clipboard;
    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
      if (call.method == 'Clipboard.setData') {
        clipboard = (call.arguments as Map)['text'] as String;
      }
      return null;
    });
    addTearDown(
      () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
    );
    await tester.pumpWidget(
      MaterialApp(
        theme: nexdeskTheme(Brightness.light),
        home: Scaffold(
          body: AssistPage(
            validator: null,
            host: host,
            connecting: false,
            active: true,
            onConnect: (_) async {},
            onReceiverChanged: (_) async {},
            onSettings: () {},
          ),
        ),
      ),
    );

    expect(find.text('482 *** 357'), findsOneWidget);
    expect(find.text('Ko9dQ7'), findsNothing);
    await tester.tap(find.byTooltip('显示识别码'));
    await tester.pumpAndSettle();
    expect(find.text('482 071 357'), findsOneWidget);
    await tester.tap(find.byTooltip('复制临时密码'));
    await tester.pumpAndSettle();
    expect(clipboard, 'Ko9dQ7');
    await tester.tap(find.text('连接模式-临时密码'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('仅使用安全密码'));
    await tester.pumpAndSettle();
    expect(find.text('修改安全密码'), findsOneWidget);
    expect(find.text('本机接收程序暂不可用。'), findsOneWidget);
    expect(
      tester.widget<NdButton>(find.widgetWithText(NdButton, '保存')).onPressed,
      isNull,
    );
    await tester.tap(find.text('关闭'));
    await tester.pumpAndSettle();

    await tester.tap(find.text('局域网直连'));
    await tester.pumpAndSettle();
    expect(find.text('192.***.***.105'), findsOneWidget);
    await tester.tap(find.byTooltip('复制局域网地址'));
    await tester.pumpAndSettle();
    expect(clipboard, '192.168.2.105:53980');
    expect(find.text('t7EdJ8'), findsNothing);
  });

  testWidgets(
    'persists display controls and presents disabled phase two controls',
    (tester) async {
      await tester.binding.setSurfaceSize(const Size(960, 620));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      var prefs = const WorkspacePreferences();
      var category = SettingsCategory.display;
      await tester.pumpWidget(
        MaterialApp(
          theme: nexdeskTheme(Brightness.dark),
          home: Scaffold(
            body: StatefulBuilder(
              builder: (context, update) => SettingsPage(
                category: category,
                onCategory: (value) => update(() => category = value),
                preferences: prefs,
                host: null,
                saving: false,
                onSave: (value) async {
                  update(() => prefs = value);
                },
                onReceiverChanged: (_) async {},
                onResetPresets: () {},
                onSaveProxy: (_, _) async => false,
                onTemporaryPassword: () {},
              ),
            ),
          ),
        ),
      );
      await tester.tap(find.text('窗口模式'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('全屏模式').last);
      await tester.pumpAndSettle();
      expect(prefs.enabled('fullscreen'), isTrue);
      final trueColor = find.byWidgetPredicate(
        (widget) => widget is NdSwitch && widget.label == '真彩 4:4:4',
      );
      expect(tester.widget<NdSwitch>(trueColor).value, isTrue);
      await tester.ensureVisible(trueColor);
      await tester.tap(trueColor);
      await tester.pumpAndSettle();
      expect(prefs.get<bool>('chroma_444'), isFalse);
      final phase = find.byWidgetPredicate(
        (widget) => widget is NdSwitch && widget.label == '虚拟屏幕 阶段 2',
      );
      expect(tester.widget<NdSwitch>(phase).onChanged, isNull);
      await tester.tap(find.byKey(const ValueKey('settings-category-input')));
      await tester.pumpAndSettle();
      final invert = find.byWidgetPredicate(
        (widget) => widget is NdSwitch && widget.label == '反转滚轮方向',
      );
      await tester.ensureVisible(invert);
      await tester.tap(invert);
      await tester.pumpAndSettle();
      expect(prefs.enabled('invert_wheel'), isTrue);
      await tester.tap(find.byKey(const ValueKey('settings-category-display')));
      await tester.pumpAndSettle();
      expect(find.text('全屏模式'), findsWidgets);
      expect(tester.takeException(), isNull);
    },
  );

  test('diagnostics only export approved fields and values', () {
    final result = sanitizedDesktopDiagnostics(
      platform: 'windows',
      version: '0.1.13',
      receiverReady: true,
      receiverExitStatus: '0xC0000005',
      directoryStatus: 'https://private.example.test',
      history: [
        {
          'direction': 'incoming',
          'mode': 'lan',
          'time': 136,
          'outcome': 'connected',
          'ip': '192.168.1.105',
          'password': 'fixture',
          'path': r'C:\Users\Example\private',
        },
        {'direction': 'incoming', 'mode': 'id', 'outcome': 'private event'},
      ],
    );
    expect(result['directory'], 'unconfigured');
    expect(result['receiver_exit_status'], '0xC0000005');
    expect(result['session_events'], [
      {
        'direction': 'incoming',
        'mode': 'lan',
        'time': 136,
        'outcome': 'connected',
      },
    ]);
    final json = jsonEncode(result);
    expect(json, isNot(contains('private')));
    expect(json, isNot(contains('192.168')));
    expect(json, isNot(contains('fixture')));
  });

  testWidgets('exports only diagnostics to the selected local folder', (
    tester,
  ) async {
    final dir = Directory.systemTemp.createTempSync('nexdesk-diagnostics-');
    addTearDown(() {
      for (final file in dir.listSync().whereType<File>()) {
        file.deleteSync();
      }
      dir.deleteSync();
    });
    final messenger = tester.binding.defaultBinaryMessenger;
    const channel = MethodChannel('dev.nexdesk/m1_texture');
    messenger.setMockMethodCallHandler(channel, (call) async {
      expect(call.method, 'selectDirectory');
      return dir.path;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    await tester.pumpWidget(
      const MaterialApp(home: Scaffold(body: FeedbackPage(host: null))),
    );
    await tester.enterText(find.byType(TextField), '反馈内容样本');
    await tester.runAsync(() => tester.tap(find.text('导出本地诊断包')));
    final saved = find.textContaining('已导出 nexdesk-diag-');
    for (var attempt = 0; attempt < 50 && saved.evaluate().isEmpty; attempt++) {
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 20)),
      );
      await tester.pump(const Duration(milliseconds: 20));
    }
    expect(saved, findsOneWidget);
    final file = dir.listSync().whereType<File>().single;
    expect(file.path, endsWith('.json'));
    final content = file.readAsStringSync();
    expect(content, isNot(contains('反馈内容样本')));
    expect(jsonDecode(content)['app'], 'Twinsill');
  });
}

SettingsPage _settingsPage(
  SettingsCategory category,
  WorkspacePreferences preferences, {
  HostController? host,
  Future<void> Function(WorkspacePreferences)? onSave,
  Future<void> Function(DesktopSettings)? onReceiverChanged,
  Future<bool> Function(Map<String, Object?>, String?)? onSaveProxy,
}) => SettingsPage(
  category: category,
  preferences: preferences,
  host: host,
  saving: false,
  onCategory: (_) {},
  onSave: onSave ?? (_) async {},
  onReceiverChanged: onReceiverChanged ?? (_) async {},
  onResetPresets: () {},
  onSaveProxy: onSaveProxy ?? (_, _) async => false,
  onTemporaryPassword: () {},
);
