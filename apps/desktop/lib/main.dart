import 'dart:io';

import 'package:flutter/material.dart';

import 'connection/target_validator.dart';
import 'lan/native_desktop.dart';
import 'lan/session_screen.dart';
import 'lan/session_window.dart';
import 'mobile/mobile_home.dart';
import 'mobile/mobile_theme.dart';
import 'preview/native_preview.dart';
import 'settings/workspace_preferences.dart';
import 'ui/app_shell.dart';
import 'ui/brand.dart';
import 'ui/components/nd_components.dart';
import 'ui/theme/nd_theme.dart';
import 'ui/theme/nd_theme_controller.dart';

Future<void> main(List<String> arguments) async {
  WidgetsFlutterBinding.ensureInitialized();
  if (Platform.isAndroid || Platform.isIOS) {
    runApp(const TwinsillApp(validator: null, mobile: true));
    return;
  }
  final bundledFontFamily = await NdFonts.bundledFamily();
  final desktop = NativeDesktop.tryLoad(NativePreview.tryLoad());
  if (arguments.length == 2 &&
      arguments.first == SessionWindowLaunch.argument) {
    final launch = SessionWindowLaunch.decode(arguments.last);
    if (desktop == null) {
      SessionWindow.onCloseRequested(() async {
        await SessionWindow.close();
      });
    }
    runApp(
      _DesktopMaterial(
        initialPreferences: launch.preferences,
        bundledFontFamily: bundledFontFamily,
        home: (_) => desktop == null
            ? Scaffold(
                body: Center(
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      const Text('远控核心不可用。'),
                      NdButton(
                        onPressed: SessionWindow.close,
                        child: const Text('关闭窗口'),
                      ),
                    ],
                  ),
                ),
              )
            : LanSessionScreen(native: desktop, launch: launch),
      ),
    );
    return;
  }
  runApp(
    TwinsillApp(
      validator: RustTargetValidator.tryLoad(),
      desktop: desktop,
      bundledFontFamily: bundledFontFamily,
    ),
  );
}

class TwinsillApp extends StatelessWidget {
  const TwinsillApp({
    super.key,
    required this.validator,
    this.desktop,
    this.mobile = false,
    this.bundledFontFamily,
  });

  final TargetValidator? validator;
  final NativeDesktop? desktop;
  final bool mobile;
  final String? bundledFontFamily;

  @override
  Widget build(BuildContext context) => mobile
      ? MaterialApp(
          title: twinsillDisplayName,
          debugShowCheckedModeBanner: false,
          theme: mobileTheme(Brightness.light),
          darkTheme: mobileTheme(Brightness.dark),
          home: const MobileHome(),
        )
      : _DesktopMaterial(
          bundledFontFamily: bundledFontFamily,
          home: (appearance) => AppShell(
            validator: validator,
            desktop: desktop,
            appearance: appearance,
          ),
        );
}

class _DesktopMaterial extends StatefulWidget {
  const _DesktopMaterial({
    required this.home,
    this.initialPreferences = const WorkspacePreferences(),
    this.bundledFontFamily,
  });

  final Widget Function(NdThemeController appearance) home;
  final WorkspacePreferences initialPreferences;
  final String? bundledFontFamily;

  @override
  State<_DesktopMaterial> createState() => _DesktopMaterialState();
}

class _DesktopMaterialState extends State<_DesktopMaterial> {
  late final _appearance = NdThemeController(widget.initialPreferences);
  late final _light = buildNexDeskTheme(
    Brightness.light,
    bundledFontFamily: widget.bundledFontFamily,
  );
  late final _dark = buildNexDeskTheme(
    Brightness.dark,
    bundledFontFamily: widget.bundledFontFamily,
  );

  @override
  void dispose() {
    _appearance.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => ValueListenableBuilder(
    valueListenable: _appearance,
    child: widget.home(_appearance),
    builder: (_, mode, home) => MaterialApp(
      title: twinsillDisplayName,
      debugShowCheckedModeBanner: false,
      theme: _light,
      darkTheme: _dark,
      themeMode: mode,
      themeAnimationDuration: NdMotion.feedback,
      builder: (_, child) =>
          NdToastOverlay(child: child ?? const SizedBox.shrink()),
      home: home,
    ),
  );
}
