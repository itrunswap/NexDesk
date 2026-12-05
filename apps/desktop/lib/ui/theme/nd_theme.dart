import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';

import 'nd_palette.dart';
import 'nd_tokens.dart';

export 'nd_palette.dart';
export 'nd_tokens.dart';

ThemeData buildNexDeskTheme(
  Brightness brightness, {
  TargetPlatform? platform,
  String? bundledFontFamily,
}) {
  platform ??= defaultTargetPlatform;
  final p = NexDeskPalette.resolve(brightness);
  final fonts = NdFonts.of(platform, bundledFamily: bundledFontFamily);
  final colors =
      ColorScheme.fromSeed(
        seedColor: p.accent,
        brightness: brightness,
      ).copyWith(
        primary: p.primary,
        onPrimary: p.primaryFg,
        primaryContainer: Color.alphaBlend(p.bgActive, p.bgCard),
        onPrimaryContainer: p.text,
        secondary: p.accent,
        onSecondary: p.accentFg,
        secondaryContainer: Color.alphaBlend(p.accentSoft, p.bgCard),
        onSecondaryContainer: p.text,
        surface: p.bgCard,
        onSurface: p.text,
        onSurfaceVariant: p.textSecondary,
        surfaceContainerLowest: p.bgSidebar,
        surfaceContainerLow: p.bgShell,
        surfaceContainer: p.bgSubtle,
        surfaceContainerHigh: p.bgElevated,
        surfaceContainerHighest: Color.alphaBlend(p.bgActive, p.bgElevated),
        outline: p.borderStrong,
        outlineVariant: p.border,
        shadow: p.shadow,
        error: p.dangerText,
      );
  final small = RoundedRectangleBorder(
    borderRadius: BorderRadius.circular(NdRadius.sm),
  );
  final card = RoundedRectangleBorder(
    borderRadius: BorderRadius.circular(NdRadius.lg),
    side: BorderSide(color: p.border),
  );
  final menu = RoundedRectangleBorder(
    borderRadius: BorderRadius.circular(NdRadius.md),
    side: BorderSide(color: p.borderStrong),
  );
  final field = OutlineInputBorder(
    borderRadius: BorderRadius.circular(NdRadius.md),
    borderSide: p.isDark ? BorderSide(color: p.border) : BorderSide.none,
  );
  final theme = ThemeData(
    platform: platform,
    fontFamily: fonts.family,
    fontFamilyFallback: fonts.fallback,
    colorScheme: colors,
    scaffoldBackgroundColor: p.bgShell,
    dividerColor: p.border,
    splashFactory: NoSplash.splashFactory,
    appBarTheme: AppBarThemeData(
      centerTitle: false,
      backgroundColor: p.bgSurface,
      foregroundColor: p.text,
      surfaceTintColor: NexDeskPalette.clear,
      elevation: 0,
      scrolledUnderElevation: 0,
    ),
    cardTheme: CardThemeData(
      color: p.bgCard,
      surfaceTintColor: NexDeskPalette.clear,
      elevation: 0,
      shape: card,
    ),
    dialogTheme: DialogThemeData(
      backgroundColor: p.bgElevated,
      surfaceTintColor: NexDeskPalette.clear,
      shape: card,
      actionsPadding: const EdgeInsets.fromLTRB(
        NdSpace.xl,
        0,
        NdSpace.xl,
        NdSpace.lg,
      ),
    ),
    popupMenuTheme: PopupMenuThemeData(
      color: p.bgElevated,
      shadowColor: p.shadow,
      surfaceTintColor: NexDeskPalette.clear,
      shape: menu,
    ),
    inputDecorationTheme: InputDecorationThemeData(
      filled: true,
      fillColor: p.bgSubtle,
      hoverColor: p.bgHover,
      isDense: true,
      contentPadding: const EdgeInsets.all(NdSpace.md),
      hintStyle: NdTextStyle.body.copyWith(color: p.textSecondary),
      errorMaxLines: 2,
      border: field,
      enabledBorder: field,
      focusedBorder: field.copyWith(
        borderSide: BorderSide(color: p.borderFocus),
      ),
    ),
    filledButtonTheme: FilledButtonThemeData(
      style: FilledButton.styleFrom(
        backgroundColor: p.primary,
        foregroundColor: p.primaryFg,
        disabledBackgroundColor: p.bgSubtle,
        disabledForegroundColor: p.textSecondary,
        minimumSize: const Size(64, 36),
        shape: small,
        textStyle: NdTextStyle.button,
      ),
    ),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: OutlinedButton.styleFrom(
        foregroundColor: p.text,
        minimumSize: const Size(40, 36),
        shape: small,
        side: BorderSide(color: p.borderStrong),
      ),
    ),
    textButtonTheme: TextButtonThemeData(
      style: TextButton.styleFrom(shape: small, textStyle: NdTextStyle.button),
    ),
    snackBarTheme: SnackBarThemeData(
      behavior: SnackBarBehavior.floating,
      backgroundColor: p.bgElevated,
      contentTextStyle: NdTextStyle.body.copyWith(color: p.text),
      shape: menu.copyWith(side: BorderSide(color: p.border)),
    ),
    extensions: [p],
  );
  return theme.copyWith(
    textTheme: theme.textTheme
        .copyWith(
          headlineSmall: NdTextStyle.title.copyWith(color: p.text),
          titleLarge: NdTextStyle.title.copyWith(color: p.text),
          titleMedium: NdTextStyle.heading.copyWith(color: p.text),
          bodyLarge: NdTextStyle.body.copyWith(color: p.text),
          bodyMedium: NdTextStyle.body.copyWith(color: p.text),
          bodySmall: NdTextStyle.caption.copyWith(color: p.textSecondary),
          labelLarge: NdTextStyle.label.copyWith(color: p.text),
          labelMedium: NdTextStyle.caption.copyWith(color: p.textSecondary),
        )
        .apply(fontFamily: fonts.family, fontFamilyFallback: fonts.fallback),
  );
}
