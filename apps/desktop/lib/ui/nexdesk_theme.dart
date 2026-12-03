import 'package:flutter/material.dart';

abstract final class NexDeskTokens {
  static const bgApp = Color(0xFFF7F4EE);
  static const bgSidebar = Color(0xFFFDFBF7);
  static const bgCard = Color(0xFFFFFFFF);
  static const bgSubtle = Color(0xFFF4EFE6);
  static const bgPillActive = Color(0xFFF5EBD8);
  static const border = Color(0xFFEAE3D7);
  static const borderStrong = Color(0xFFDFD5C5);
  static const accent = Color(0xFF9A6314);
  static const accentHover = Color(0xFF83520E);
  static const accentBorder = Color(0xFFD9A754);
  static const textPrimary = Color(0xFF221D16);
  static const textMuted = Color(0xFF6E655A);
  static const textFaint = Color(0xFF9C9286);
  static const onlineGreen = Color(0xFF2F9E5B);
  static const selfBlue = Color(0xFF2F6FE4);
  static const danger = Color(0xFFD64545);

  static const radiusSm = 8.0;
  static const radiusMd = 12.0;
  static const radiusLg = 16.0;

  static Color sidebar(BuildContext context) =>
      _dark(context) ? const Color(0xFF1C1813) : bgSidebar;
  static Color quiet(BuildContext context) =>
      _dark(context) ? const Color(0xFFAFA294) : textFaint;
  static Color online(BuildContext context) =>
      _dark(context) ? const Color(0xFF74D697) : onlineGreen;
  static Color blue(BuildContext context) =>
      _dark(context) ? const Color(0xFF99B9FF) : selfBlue;
  static Color accentWash(BuildContext context) =>
      _dark(context) ? const Color(0xFF3B2E1B) : const Color(0xFFFBF4E6);
  static bool _dark(BuildContext context) =>
      Theme.of(context).brightness == Brightness.dark;
}

ThemeData nexdeskTheme(Brightness brightness) {
  final dark = brightness == Brightness.dark;
  final colors =
      ColorScheme.fromSeed(
        seedColor: NexDeskTokens.accent,
        brightness: brightness,
      ).copyWith(
        primary: dark ? NexDeskTokens.accentBorder : NexDeskTokens.accent,
        onPrimary: dark ? const Color(0xFF271B0C) : Colors.white,
        primaryContainer: dark
            ? const Color(0xFF46341C)
            : NexDeskTokens.bgPillActive,
        onPrimaryContainer: dark
            ? const Color(0xFFF5D096)
            : NexDeskTokens.accent,
        surface: dark ? const Color(0xFF211D17) : NexDeskTokens.bgCard,
        onSurface: dark ? const Color(0xFFF5EEE4) : NexDeskTokens.textPrimary,
        onSurfaceVariant: dark
            ? const Color(0xFFC2B5A5)
            : NexDeskTokens.textMuted,
        surfaceContainerLowest: dark
            ? const Color(0xFF1C1813)
            : NexDeskTokens.bgSidebar,
        surfaceContainerLow: dark
            ? const Color(0xFF171410)
            : NexDeskTokens.bgApp,
        surfaceContainer: dark
            ? const Color(0xFF2D261E)
            : NexDeskTokens.bgSubtle,
        surfaceContainerHigh: dark
            ? const Color(0xFF322B22)
            : const Color(0xFFF1EBE0),
        surfaceContainerHighest: dark
            ? const Color(0xFF3C3328)
            : const Color(0xFFEEE8DD),
        outline: dark ? const Color(0xFF594B3D) : NexDeskTokens.borderStrong,
        outlineVariant: dark ? const Color(0xFF42372B) : NexDeskTokens.border,
        error: dark ? const Color(0xFFFFA29C) : NexDeskTokens.danger,
      );
  final shape = RoundedRectangleBorder(
    borderRadius: BorderRadius.circular(NexDeskTokens.radiusSm),
  );
  final dialogShape = RoundedRectangleBorder(
    borderRadius: BorderRadius.circular(NexDeskTokens.radiusLg),
    side: BorderSide(color: colors.outline),
  );
  final field = OutlineInputBorder(
    borderRadius: BorderRadius.circular(10),
    borderSide: BorderSide(color: colors.outlineVariant),
  );
  final theme = ThemeData(
    colorScheme: colors,
    scaffoldBackgroundColor: colors.surfaceContainerLow,
    dividerColor: colors.outlineVariant,
    splashFactory: NoSplash.splashFactory,
    appBarTheme: AppBarThemeData(
      centerTitle: false,
      backgroundColor: colors.surface,
      foregroundColor: colors.onSurface,
      surfaceTintColor: Colors.transparent,
      elevation: 0,
      scrolledUnderElevation: 0,
    ),
    dialogTheme: DialogThemeData(
      backgroundColor: colors.surface,
      surfaceTintColor: Colors.transparent,
      shape: dialogShape,
      actionsPadding: const EdgeInsets.fromLTRB(20, 0, 20, 18),
    ),
    popupMenuTheme: PopupMenuThemeData(
      color: colors.surface,
      surfaceTintColor: Colors.transparent,
      shape: dialogShape,
    ),
    cardTheme: CardThemeData(
      color: colors.surface,
      surfaceTintColor: Colors.transparent,
      elevation: 0,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(14),
        side: BorderSide(color: colors.outlineVariant),
      ),
    ),
    inputDecorationTheme: InputDecorationThemeData(
      filled: true,
      fillColor: colors.surfaceContainer,
      hoverColor: colors.primary.withValues(alpha: .035),
      isDense: true,
      contentPadding: const EdgeInsets.symmetric(horizontal: 13, vertical: 12),
      hintStyle: TextStyle(
        color: dark ? const Color(0xFFAFA294) : NexDeskTokens.textFaint,
        fontSize: 13,
      ),
      errorMaxLines: 2,
      border: field,
      enabledBorder: field,
      focusedBorder: field.copyWith(
        borderSide: const BorderSide(
          color: NexDeskTokens.accentBorder,
          width: 1.4,
        ),
      ),
    ),
    filledButtonTheme: FilledButtonThemeData(
      style: ButtonStyle(
        backgroundColor: WidgetStateProperty.resolveWith((states) {
          if (states.contains(WidgetState.disabled)) {
            return dark ? const Color(0xFF4A4032) : const Color(0xFFD8C8AE);
          }
          if (states.contains(WidgetState.hovered) ||
              states.contains(WidgetState.pressed)) {
            return dark ? const Color(0xFFE9B964) : NexDeskTokens.accentHover;
          }
          return colors.primary;
        }),
        foregroundColor: WidgetStateProperty.resolveWith((states) {
          if (states.contains(WidgetState.disabled)) {
            return dark
                ? colors.onSurface.withValues(alpha: .55)
                : const Color(0xFFFFFDF9);
          }
          return colors.onPrimary;
        }),
        minimumSize: const WidgetStatePropertyAll(Size(64, 36)),
        shape: WidgetStatePropertyAll(shape),
        textStyle: const WidgetStatePropertyAll(
          TextStyle(fontSize: 13, fontWeight: FontWeight.w600),
        ),
      ),
    ),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: OutlinedButton.styleFrom(
        foregroundColor: colors.onSurface,
        minimumSize: const Size(40, 36),
        shape: shape,
        side: BorderSide(color: colors.outlineVariant),
      ),
    ),
    textButtonTheme: TextButtonThemeData(
      style: TextButton.styleFrom(shape: shape),
    ),
    snackBarTheme: SnackBarThemeData(
      behavior: SnackBarBehavior.floating,
      backgroundColor: const Color(0xFF2A231B),
      contentTextStyle: const TextStyle(color: Colors.white),
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(10),
        side: BorderSide(color: colors.outlineVariant),
      ),
    ),
  );
  return theme.copyWith(
    textTheme: theme.textTheme.copyWith(
      titleLarge: TextStyle(
        color: colors.onSurface,
        fontSize: 20,
        fontWeight: FontWeight.w700,
      ),
      titleMedium: TextStyle(
        color: colors.onSurface,
        fontSize: 16,
        fontWeight: FontWeight.w700,
      ),
      bodyMedium: TextStyle(
        color: colors.onSurface,
        fontSize: 13.5,
        height: 1.4,
      ),
      bodySmall: TextStyle(
        color: colors.onSurfaceVariant,
        fontSize: 12.5,
        height: 1.45,
      ),
      labelLarge: TextStyle(
        color: colors.onSurface,
        fontSize: 13,
        fontWeight: FontWeight.w600,
      ),
      labelMedium: TextStyle(
        color: colors.onSurfaceVariant,
        fontSize: 12.5,
        fontWeight: FontWeight.w600,
      ),
    ),
  );
}

class NexDeskMark extends StatelessWidget {
  const NexDeskMark({super.key, this.size = 34});

  final double size;

  @override
  Widget build(BuildContext context) => Container(
    width: size,
    height: size,
    alignment: Alignment.center,
    decoration: BoxDecoration(
      borderRadius: BorderRadius.circular(9),
      gradient: const LinearGradient(
        begin: Alignment.topLeft,
        end: Alignment.bottomRight,
        colors: [Color(0xFFBA7B1D), Color(0xFF84500B)],
      ),
      boxShadow: const [
        BoxShadow(
          color: Color(0x409A6314),
          blurRadius: 8,
          offset: Offset(0, 3),
        ),
      ],
    ),
    child: Text(
      'N',
      style: TextStyle(
        color: Colors.white,
        fontSize: size / 2,
        fontWeight: FontWeight.w800,
      ),
    ),
  );
}
