import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:twinsill_desktop/connection/desktop_settings.dart';
import 'package:twinsill_desktop/connection/target_validator.dart';
import 'package:twinsill_desktop/lan/native_desktop.dart';
import 'package:twinsill_desktop/lan/session_window.dart';
import 'package:twinsill_desktop/main.dart';
import 'package:twinsill_desktop/preview/native_preview.dart';
import 'package:twinsill_desktop/settings/workspace_preferences.dart';
import 'package:twinsill_desktop/ui/app_shell.dart';
import 'package:twinsill_desktop/ui/components/nd_components.dart';
import 'package:twinsill_desktop/ui/brand.dart';
import 'package:twinsill_desktop/ui/theme/nd_theme.dart';
import 'package:twinsill_desktop/ui/window_title_bar.dart';
import 'package:twinsill_desktop/ui/workspace_sidebar.dart';

void main() {
  test('system mode and legacy launch preferences use two palettes', () {
    const initial = WorkspacePreferences();
    expect(initial.themeMode, ThemeMode.system);
    expect(
      NexDeskPalette.resolve(Brightness.dark),
      same(NexDeskPalette.obsidian),
    );
    expect(
      NexDeskPalette.resolve(Brightness.light),
      same(NexDeskPalette.porcelain),
    );

    final preferences = WorkspacePreferences.fromJson({
      'theme_preset': 'warm_paper',
      'theme_mode': 'light',
      'proxy': {'enabled': true},
    });
    expect(preferences.themeMode, ThemeMode.light);
    expect(preferences.toJson().containsKey('theme_preset'), isFalse);

    final launch = SessionWindowLaunch(
      viewer: 1,
      address: '192.168.1.20',
      port: 53980,
      origin: null,
      settings: const DesktopSettings(),
      saved: false,
      preferences: preferences,
    );
    final wire = jsonDecode(launch.encode()) as Map<String, dynamic>;
    final settings = wire['preferences'] as Map;
    expect(settings['theme_mode'], 'light');
    expect(settings.containsKey('theme_preset'), isFalse);
    expect(settings.containsKey('proxy'), isFalse);

    settings['theme_preset'] = 'warm_paper';
    expect(
      SessionWindowLaunch.decode(jsonEncode(wire)).preferences.themeMode,
      ThemeMode.light,
    );
    settings.remove('theme_mode');
    expect(
      SessionWindowLaunch.decode(jsonEncode(wire)).preferences.themeMode,
      ThemeMode.system,
    );
  });

  test(
    'desktop typography provides platform fallbacks and tabular metrics',
    () {
      const textFallback = [
        'HarmonyOS Sans SC',
        'Microsoft YaHei UI',
        'Segoe UI',
        'PingFang SC',
        'Noto Sans CJK SC',
      ];
      for (final style in const [
        NdTextStyle.title,
        NdTextStyle.identifier,
        NdTextStyle.heading,
        NdTextStyle.body,
        NdTextStyle.label,
        NdTextStyle.button,
        NdTextStyle.caption,
        NdTextStyle.tableHeader,
      ]) {
        expect(style.fontFamily, 'Inter');
        expect(style.fontFamilyFallback, textFallback);
      }
      expect(NdTextStyle.caption.fontSize, 12.5);
      for (final (platform, fallback, mono) in const [
        (
          TargetPlatform.windows,
          ['Noto Sans SC', 'Microsoft YaHei UI', 'Segoe UI'],
          ['Cascadia Mono', 'JetBrains Mono', 'Consolas'],
        ),
        (
          TargetPlatform.macOS,
          ['.AppleSystemUIFont', 'PingFang SC'],
          ['SF Mono', 'Menlo'],
        ),
        (
          TargetPlatform.linux,
          ['Noto Sans CJK SC', 'Ubuntu', 'Cantarell'],
          ['JetBrains Mono', 'DejaVu Sans Mono'],
        ),
      ]) {
        final theme = buildNexDeskTheme(Brightness.light, platform: platform);
        final body = theme.textTheme.bodyMedium!;
        expect(body.fontFamily, 'Inter');
        expect(body.fontFamilyFallback, ['HarmonyOS Sans SC', ...fallback]);
        expect(body.fontWeight, FontWeight.w400);
        expect(body.fontSize, 13.5);
        expect(theme.textTheme.titleLarge!.fontFamily, 'Inter');
        expect(theme.textTheme.titleLarge!.fontSize, 18);
        expect(theme.textTheme.titleLarge!.fontWeight, FontWeight.w600);
        expect(NdTextStyle.identifier.fontSize, 24);
        expect(NdTextStyle.identifier.fontWeight, FontWeight.w400);
        expect(NdTextStyle.identifier.letterSpacing, 0.4);
        expect(
          NdTextStyle.identifier.fontFeatures,
          NdTextStyle.tnum.fontFeatures,
        );
        final numbers = NdTextStyle.monospace(platform);
        expect(numbers.fontFamily, mono.first);
        expect(numbers.fontFamilyFallback, [...mono.skip(1), ...textFallback]);
        expect(numbers.fontFeatures, NdTextStyle.tnum.fontFeatures);
      }
    },
  );

  test(
    'embedded fonts take priority before the platform fallback stack',
    () async {
      final manifest = _FontManifestBundle('''
      [
        {"family":"HarmonyOS_Sans_SC","fonts":[{"asset":"assets/fonts/HarmonyOS_Sans_SC_Regular.ttf"}]},
        {"family":"MiSans","fonts":[{"asset":"assets/fonts/MiSans-Regular.ttf","weight":400}]}
      ]
      ''');
      final family = await NdFonts.bundledFamily(bundle: manifest);
      expect(family, 'MiSans');
      final dark = buildNexDeskTheme(
        Brightness.dark,
        platform: TargetPlatform.windows,
        bundledFontFamily: family,
      );
      expect(dark.textTheme.bodyMedium!.fontFamily, 'Inter');
      expect(dark.textTheme.bodyMedium!.fontFamilyFallback, [
        'MiSans',
        'Noto Sans SC',
        'Microsoft YaHei UI',
        'Segoe UI',
      ]);
      expect(
        await NdFonts.bundledFamily(bundle: _FontManifestBundle('[]')),
        isNull,
      );
      expect(
        await NdFonts.bundledFamily(bundle: _FontManifestBundle(null)),
        isNull,
      );
      expect(
        await NdFonts.bundledFamily(bundle: _FontManifestBundle('{')),
        isNull,
      );
      expect(
        await NdFonts.bundledFamily(
          bundle: _FontManifestBundle('''
      [{"family":"HarmonyOS Sans SC","fonts":[{"asset":"assets/fonts/HarmonyOS_Sans_SC_Regular.ttf"}]}]
      '''),
        ),
        'HarmonyOS Sans SC',
      );
    },
  );

  testWidgets('button and segmented labels inherit the themed font stack', (
    tester,
  ) async {
    final theme = buildNexDeskTheme(
      Brightness.light,
      platform: TargetPlatform.windows,
    );
    await tester.pumpWidget(
      MaterialApp(
        theme: theme,
        home: Scaffold(
          body: Column(
            children: [
              NdButton(onPressed: () {}, child: const Text('连接')),
              NdButton(
                variant: NdButtonVariant.navigation,
                active: true,
                onPressed: () {},
                child: const Text('设备'),
              ),
              NdSegmented<bool>(
                value: true,
                options: const {true: '设备 ID', false: '局域网直连'},
                onChanged: (_) {},
              ),
            ],
          ),
        ),
      ),
    );

    for (final label in ['连接', '设备', '设备 ID', '局域网直连']) {
      final style = DefaultTextStyle.of(tester.element(find.text(label))).style;
      expect(style.fontFamily, 'Inter', reason: label);
      expect(
        style.fontFamilyFallback,
        contains('HarmonyOS Sans SC'),
        reason: label,
      );
      expect(
        style.fontFamilyFallback,
        theme.textTheme.bodyMedium!.fontFamilyFallback,
        reason: label,
      );
    }
  });

  testWidgets('light surfaces, badges and selected navigation use fills', (
    tester,
  ) async {
    final theme = buildNexDeskTheme(
      Brightness.light,
      platform: TargetPlatform.windows,
    );
    final p = NexDeskPalette.porcelain;
    const filledCard = ValueKey('filled-card');
    const blueBadge = ValueKey('blue-badge');
    const neutralBadge = ValueKey('neutral-badge');
    await tester.pumpWidget(
      MaterialApp(
        theme: theme,
        home: Scaffold(
          body: Row(
            children: [
              WorkspaceSidebar(
                destination: WorkspaceDestination.devices,
                onSelect: (_) {},
                onCommands: () {},
                compact: false,
                online: false,
                status: '本机已就绪',
                sessions: 0,
                onlineDevices: 0,
                transfers: 0,
                receiverEnabled: false,
                onReceiverChanged: (_) {},
              ),
              const NdCard(
                key: filledCard,
                filled: true,
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    NdBadge('本设备', key: blueBadge, tone: NdBadgeTone.blue),
                    NdBadge('临时密码', key: neutralBadge),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
    BoxDecoration decoration(Key key) =>
        tester
                .widget<Container>(
                  find
                      .descendant(
                        of: find.byKey(key),
                        matching: find.byType(Container),
                      )
                      .first,
                )
                .decoration!
            as BoxDecoration;

    expect(theme.scaffoldBackgroundColor, const Color(0xFFFFFFFF));
    expect(p.bgSurface, theme.scaffoldBackgroundColor);
    expect(p.bgSidebar, const Color(0xFFF4F6FA));
    expect(p.text, const Color(0xFF1D2129));
    expect(p.textSecondary, const Color(0xFF4E5969));
    expect(p.textMuted, const Color(0xFF86909C));
    expect(p.accentHover, const Color(0xFF0958D9));
    final card = decoration(filledCard);
    expect(card.color, const Color(0xFFF5F7FA));
    expect(card.border, isNull);
    expect(card.borderRadius, BorderRadius.circular(10));
    final badge = decoration(blueBadge);
    expect(badge.color, const Color(0xFFEBF3FF));
    expect(badge.border, isNull);
    expect(decoration(neutralBadge).color, const Color(0xFFF2F4F7));
    expect(decoration(neutralBadge).border, isNull);

    Finder navPart(String key, Type type) => find.descendant(
      of: find.byKey(ValueKey(key)),
      matching: find.byType(type),
    );
    const activeNav = 'workspace-nav-devices';
    final background = decoration(const ValueKey(activeNav));
    expect(background.color, badge.color);
    expect(background.border, Border.all(color: NexDeskPalette.clear));
    TextStyle style(String key) => tester
        .widget<DefaultTextStyle>(navPart(key, DefaultTextStyle).first)
        .style;
    final selected = style(activeNav);
    final idle = style('workspace-nav-assist');
    expect(selected.color, const Color(0xFF1677FF));
    expect(selected.fontWeight, FontWeight.w400);
    expect(idle.fontWeight, FontWeight.w400);
    expect(idle.fontSize, 13.5);
    final navIcons = find.descendant(
      of: find.byType(WorkspaceSidebar),
      matching: find.byType(NdIcon),
    );
    final glyphs = tester.widgetList<NdIcon>(navIcons).toList();
    expect(
      glyphs.singleWhere((icon) => icon.glyph == NdGlyph.desktop).filled,
      isTrue,
    );
    expect(
      glyphs.singleWhere((icon) => icon.glyph == NdGlyph.link).filled,
      isFalse,
    );
    final commands = decoration(const ValueKey('workspace-commands'));
    expect(
      commands.border,
      Border.all(color: p.borderFocus.withValues(alpha: 0)),
    );
    expect(commands.color, p.bgSubtle);
    final logo = tester.widget<Image>(
      find.descendant(
        of: find.byType(TwinsillMark),
        matching: find.byType(Image),
      ),
    );
    expect(logo.image, const AssetImage('assets/twinsill.png'));
    expect(find.text(twinsillDisplayName), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('bundles three static weights for each desktop font', (
    tester,
  ) async {
    await tester.runAsync(() async {
      final manifest =
          jsonDecode(await rootBundle.loadString('FontManifest.json')) as List;
      for (final family in [NdFonts.latin, NdFonts.chinese]) {
        final entry = manifest.whereType<Map>().singleWhere(
          (entry) => entry['family'] == family,
        );
        final fonts = (entry['fonts'] as List).whereType<Map>();
        expect(fonts.map((face) => face['weight']), [400, 500, 600]);
        for (final face in fonts) {
          final data = await rootBundle.load(face['asset'] as String);
          expect(data.getUint32(0), 0x00010000);
          final tableOffsets = <int, int>{};
          for (var i = 0; i < data.getUint16(4); i++) {
            final record = 12 + 16 * i;
            tableOffsets[data.getUint32(record)] = data.getUint32(record + 8);
          }
          expect(tableOffsets.containsKey(0x66766172), isFalse); // fvar
          final os2 = tableOffsets[0x4f532f32]!; // OS/2
          expect(data.getUint16(os2 + 4), face['weight']);
        }
      }
      expect(
        await rootBundle.loadString('assets/fonts/LICENSE.txt'),
        contains('Huawei Device'),
      );
    });
  });

  testWidgets('only the Windows shell delegates caption actions to Win32', (
    tester,
  ) async {
    const channel = MethodChannel('dev.nexdesk/window');
    final messenger = tester.binding.defaultBinaryMessenger;
    final calls = <String>[];
    messenger.setMockMethodCallHandler(channel, (call) async {
      calls.add(call.method);
      return call.method != 'isMaximized';
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    Widget shell(TargetPlatform platform) => MaterialApp(
      theme: buildNexDeskTheme(Brightness.light, platform: platform),
      home: const AppShell(validator: null),
    );

    await tester.pumpWidget(shell(TargetPlatform.windows));
    await tester.pumpAndSettle();
    expect(tester.getSize(find.byType(WindowTitleBar)).height, 36);
    await tester.drag(
      find.byKey(const ValueKey('window-drag-region')),
      const Offset(80, 0),
    );
    await tester.tap(find.byTooltip('最小化'));
    await tester.tap(find.byTooltip('最大化'));
    await tester.pump();
    expect(calls, ['isMaximized', 'startDrag', 'minimize', 'toggleMaximize']);
    await messenger.handlePlatformMessage(
      channel.name,
      channel.codec.encodeMethodCall(
        const MethodCall('maximizedChanged', true),
      ),
      null,
    );
    await tester.pump();
    expect(find.byTooltip('还原窗口'), findsOneWidget);
    await tester.tap(find.byTooltip('关闭窗口'));
    expect(calls.last, 'close');

    for (final platform in [TargetPlatform.macOS, TargetPlatform.linux]) {
      await tester.pumpWidget(shell(platform));
      await tester.pumpAndSettle();
      expect(find.byType(WindowTitleBar), findsNothing);
    }
  });

  test(
    'workspace storage persists mode and accepts old theme keys',
    () async {
      final native = NativeDesktop.tryLoad(NativePreview.tryLoad())!;
      final before = WorkspacePreferences.fromJson(
        await native.local({'operation': 'workspace_preferences'}),
      );
      addTearDown(
        () => native.local({
          'operation': 'save_workspace_preferences',
          'settings': before.toJson(),
        }),
      );
      for (final mode in ThemeMode.values) {
        await native.local({
          'operation': 'save_workspace_preferences',
          'settings': {
            ...before.withThemeMode(mode).toJson(),
            'theme_preset': 'warm_paper',
          },
        });
        final reloaded = NativeDesktop.tryLoad(NativePreview.tryLoad())!;
        final value =
            await reloaded.local({'operation': 'workspace_preferences'}) as Map;
        final saved = WorkspacePreferences.fromJson(value);
        expect(value.containsKey('theme_preset'), isFalse);
        expect(saved.themeMode, mode);
        expect(saved.wheelSpeed, before.wheelSpeed);
      }
    },
    skip:
        const String.fromEnvironment('NEXDESK_CORE_LIBRARY').isEmpty ||
        !Platform.environment.containsKey('NEXDESK_DATA_DIR'),
  );

  testWidgets(
    'compact fields, finite button sizes, loading and switch semantics',
    (tester) async {
      final input = TextEditingController();
      addTearDown(input.dispose);
      const field = ValueKey('demo-input');
      const toggle = ValueKey('demo-switch');
      var activations = 0;
      var enabled = false;
      var selected = 30;
      await tester.pumpWidget(
        MaterialApp(
          theme: buildNexDeskTheme(Brightness.dark),
          home: Scaffold(
            body: StatefulBuilder(
              builder: (context, setState) => Column(
                children: [
                  for (final size in NdButtonSize.values)
                    NdButton(
                      key: ValueKey(size),
                      size: size,
                      onPressed: () => activations++,
                      child: Text(size.name),
                    ),
                  NdButton(
                    loading: true,
                    onPressed: () => activations++,
                    child: const Text('保存中'),
                  ),
                  NdInput(
                    key: field,
                    controller: input,
                    mono: true,
                    errorText: input.text.isEmpty ? null : '需要有效识别码',
                    onChanged: (_) => setState(() {}),
                  ),
                  NdSelect<int>(
                    value: selected,
                    width: 160,
                    options: const {30: '30 FPS', 60: '60 FPS'},
                    onChanged: (next) => setState(() => selected = next!),
                  ),
                  NdSwitch(
                    key: toggle,
                    value: enabled,
                    label: '共享测试',
                    onChanged: (value) => setState(() => enabled = value),
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      for (final size in NdButtonSize.values) {
        expect(tester.getSize(find.byKey(ValueKey(size))).height, size.height);
      }
      expect(tester.getSize(find.byKey(field)).height, 32);
      expect(tester.getSize(find.byKey(toggle)), const Size(32, 18));
      await tester.tap(find.text('保存中'));
      expect(activations, 0);
      await tester.tap(find.byKey(ValueKey(NdButtonSize.md)));
      expect(activations, 1);
      await tester.tap(find.byKey(toggle));
      expect(enabled, isTrue);
      await tester.enterText(find.byType(TextField), '123');
      await tester.pump();
      expect(find.text('需要有效识别码'), findsOneWidget);
      expect(
        tester.widget<TextField>(find.byType(TextField)).style?.fontFeatures,
        isNotEmpty,
      );
      await tester.tap(find.text('30 FPS'));
      await tester.pump(const Duration(milliseconds: 300));
      await tester.tap(find.text('60 FPS').last);
      await tester.pump(const Duration(milliseconds: 300));
      expect(selected, 60);
    },
  );

  testWidgets('modal, HUD, table and bounded toast run on the same theme', (
    tester,
  ) async {
    var opens = 0;
    bool? confirmed;
    await tester.pumpWidget(
      MaterialApp(
        theme: buildNexDeskTheme(Brightness.light),
        home: NdToastOverlay(
          child: Scaffold(
            body: Builder(
              builder: (context) => Column(
                children: [
                  const NdGlassChip(label: '60 FPS', mono: true),
                  NdDataTable(
                    headings: const ['设备', '延迟'],
                    numericColumns: const {1},
                    rows: [
                      NdTableRow(
                        cells: const [Text('办公室'), Text('12 ms')],
                        onPressed: () => opens++,
                      ),
                    ],
                  ),
                  NdButton(
                    onPressed: () => NdToastOverlay.show(context, '设置已保存'),
                    child: const Text('显示提示'),
                  ),
                  NdButton(
                    onPressed: () async {
                      confirmed = await NdModal.show<bool>(
                        context,
                        builder: (context) => NdModal(
                          title: '确认设置',
                          actions: [
                            NdButton(
                              onPressed: () => Navigator.pop(context, true),
                              child: const Text('应用设置'),
                            ),
                          ],
                          child: const NdBadge(
                            '在线',
                            tone: NdBadgeTone.green,
                            dot: true,
                          ),
                        ),
                      );
                    },
                    child: const Text('打开设置确认'),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
    expect(find.byType(BackdropFilter), findsOneWidget);
    await tester.tap(find.text('办公室'));
    expect(opens, 1);
    await tester.tap(find.text('显示提示'));
    await tester.pumpAndSettle();
    expect(find.text('设置已保存'), findsOneWidget);
    await tester.pump(NdMotion.toast);
    expect(find.text('设置已保存'), findsNothing);
    await tester.tap(find.text('打开设置确认'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('应用设置'));
    await tester.pumpAndSettle();
    expect(confirmed, isTrue);
  });

  testWidgets(
    'appearance is configured in settings and follows platform brightness',
    (tester) async {
      await tester.binding.setSurfaceSize(const Size(1040, 720));
      addTearDown(() => tester.binding.setSurfaceSize(null));
      final platform = tester.binding.platformDispatcher;
      addTearDown(platform.clearPlatformBrightnessTestValue);
      platform.platformBrightnessTestValue = Brightness.dark;
      await tester.pumpWidget(const TwinsillApp(validator: _Targets()));
      await tester.pumpAndSettle();
      expect(_palette(tester).bgShell, NexDeskPalette.obsidian.bgShell);
      expect(find.byKey(const ValueKey('workspace-top-bar')), findsNothing);
      expect(
        find.byKey(const ValueKey('workspace-theme-toggle')),
        findsNothing,
      );
      await tester.tap(find.byKey(const ValueKey('workspace-nav-settings')));
      await tester.pumpAndSettle();
      final appearance = find.byKey(
        const ValueKey('settings-category-appearance'),
      );
      expect(
        tester.widget<NdButton>(appearance).variant,
        NdButtonVariant.navigation,
      );
      await tester.tap(appearance);
      await tester.pump();
      expect(tester.widget<NdButton>(appearance).active, isTrue);
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('settings-theme-preset')), findsNothing);
      await tester.tap(find.text('亮色'));
      await tester.pumpAndSettle();
      expect(_palette(tester).bgShell, NexDeskPalette.porcelain.bgShell);
      await tester.tap(find.text('暗色'));
      await tester.pumpAndSettle();
      expect(_palette(tester).bgShell, NexDeskPalette.obsidian.bgShell);
      platform.platformBrightnessTestValue = Brightness.light;
      await tester.tap(find.text('跟随系统'));
      await tester.pumpAndSettle();
      expect(_palette(tester).bgShell, NexDeskPalette.porcelain.bgShell);
      platform.platformBrightnessTestValue = Brightness.dark;
      await tester.pumpAndSettle();
      expect(_palette(tester).bgShell, NexDeskPalette.obsidian.bgShell);
    },
  );

  testWidgets(
    'Ctrl+K and command+K filter, navigate, and resolve an IP and ID',
    (tester) async {
      await tester.pumpWidget(const TwinsillApp(validator: _Targets()));
      await tester.pumpAndSettle();
      final search = find.descendant(
        of: find.byKey(const ValueKey('nd-command-search')),
        matching: find.byType(TextField),
      );
      await _openPalette(tester, LogicalKeyboardKey.controlLeft);
      await tester.enterText(search, '前往设置');
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(find.byType(NdCommandPalette), findsNothing);
      expect(
        find.byKey(const ValueKey('settings-category-appearance')),
        findsOneWidget,
      );

      await _openPalette(tester, LogicalKeyboardKey.metaLeft);
      await tester.enterText(search, ' [fd00::20] : 49313 ');
      await tester.pump();
      expect(find.text('[fd00::20]:49313'), findsOneWidget);
      await tester.enterText(search, '012 345 678');
      await tester.pump();
      expect(find.widgetWithText(NdButton, '012 345 678'), findsOneWidget);
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pumpAndSettle();
      expect(find.byType(NdCommandPalette), findsNothing);
      expect(find.text('当前构建未加载远控核心。'), findsOneWidget);
      await tester.pump(NdMotion.toast);
    },
  );

  testWidgets('Enter and IME submit dismiss only the command palette', (
    tester,
  ) async {
    final navigator = GlobalKey<NavigatorState>();
    await tester.pumpWidget(
      MaterialApp(
        navigatorKey: navigator,
        home: const Scaffold(body: Text('主页')),
      ),
    );
    unawaited(
      navigator.currentState!.push<void>(
        MaterialPageRoute<void>(
          builder: (_) => const Scaffold(body: Text('当前工作区')),
        ),
      ),
    );
    await tester.pumpAndSettle();
    final workspace = find.text('当前工作区');
    final command = NdCommand(
      id: 'action',
      label: '执行命令',
      icon: Icons.play_arrow,
      run: () {},
    );
    final result = NdModal.show<NdCommand>(
      tester.element(workspace),
      builder: (_) => NdCommandPalette(commands: [command]),
    );
    await tester.pumpAndSettle();
    final search = tester.widget<NdSearchInput>(
      find.byKey(const ValueKey('nd-command-search')),
    );
    await tester.sendKeyDownEvent(LogicalKeyboardKey.enter);
    search.onSubmitted!('');
    await tester.sendKeyUpEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();

    expect(await result, same(command));
    expect(find.byType(NdCommandPalette), findsNothing);
    expect(workspace, findsOneWidget);
  });

  testWidgets('a lost shortcut key-up does not consume a later plain K', (
    tester,
  ) async {
    await tester.pumpWidget(const TwinsillApp(validator: _Targets()));
    await tester.pumpAndSettle();
    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.keyK);
    await tester.pumpAndSettle();
    expect(find.byType(NdCommandPalette), findsOneWidget);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);

    // Update the key state without routing the release to the focus tree.
    HardwareKeyboard.instance.handleKeyEvent(
      const KeyUpEvent(
        physicalKey: PhysicalKeyboardKey.keyK,
        logicalKey: LogicalKeyboardKey.keyK,
        timeStamp: Duration.zero,
      ),
    );
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    expect(find.byType(NdCommandPalette), findsNothing);

    var forwarded = 0;
    KeyEventResult observe(KeyEvent event) {
      if (event is KeyDownEvent &&
          event.logicalKey == LogicalKeyboardKey.keyK) {
        forwarded++;
      }
      return KeyEventResult.ignored;
    }

    final focus = FocusManager.instance;
    focus.addLateKeyEventHandler(observe);
    addTearDown(() => focus.removeLateKeyEventHandler(observe));
    await tester.sendKeyEvent(LogicalKeyboardKey.keyK);
    expect(forwarded, 1);
    expect(find.byType(NdCommandPalette), findsNothing);
    await _openPalette(tester, LogicalKeyboardKey.controlLeft);
  });
}

NexDeskPalette _palette(WidgetTester tester) =>
    tester.element(find.byType(WorkspaceSidebar)).nd;

Future<void> _openPalette(
  WidgetTester tester,
  LogicalKeyboardKey modifier,
) async {
  await tester.sendKeyDownEvent(modifier);
  await tester.sendKeyEvent(LogicalKeyboardKey.keyK);
  await tester.sendKeyUpEvent(modifier);
  await tester.pumpAndSettle();
  expect(find.byType(NdCommandPalette), findsOneWidget);
}

final class _FontManifestBundle extends CachingAssetBundle {
  _FontManifestBundle(this.manifest);

  final String? manifest;

  @override
  Future<ByteData> load(String key) async {
    final source = manifest;
    if (key != 'FontManifest.json' || source == null) {
      throw FlutterError('Missing asset $key');
    }
    return ByteData.sublistView(Uint8List.fromList(utf8.encode(source)));
  }
}

final class _Targets implements TargetValidator {
  const _Targets();

  @override
  int get defaultLanPort => 53980;

  @override
  TargetIssue? checkDeviceId(String id) =>
      RegExp(r'^\d{9}$').hasMatch(id) ? null : TargetIssue.deviceId;

  @override
  TargetIssue? checkLan(String address, String port) =>
      InternetAddress.tryParse(address) != null && int.tryParse(port) == 49313
      ? null
      : TargetIssue.address;
}
