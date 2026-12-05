import 'package:flutter/material.dart';

@immutable
final class NexDeskPalette extends ThemeExtension<NexDeskPalette> {
  const NexDeskPalette({
    required this.brightness,
    required this.bgShell,
    required this.bgSidebar,
    required this.bgSurface,
    required this.bgCard,
    required this.bgElevated,
    required this.bgSubtle,
    required this.bgHover,
    required this.bgActive,
    required this.border,
    required this.borderStrong,
    required this.text,
    required this.textSecondary,
    required this.textMuted,
    required this.primary,
    required this.primaryFg,
    required this.accent,
    required this.accentHover,
    required this.accentSoft,
    required this.accentText,
    required this.green,
    required this.greenText,
    required this.amber,
    required this.amberText,
    required this.purple,
    required this.purpleText,
    required this.danger,
    required this.dangerText,
  });

  final Brightness brightness;
  final Color bgShell;
  final Color bgSidebar;
  final Color bgSurface;
  final Color bgCard;
  final Color bgElevated;
  final Color bgSubtle;
  final Color bgHover;
  final Color bgActive;
  final Color border;
  final Color borderStrong;
  final Color text;
  final Color textSecondary;
  final Color textMuted;
  final Color primary;
  final Color primaryFg;
  final Color accent;
  final Color accentHover;
  final Color accentSoft;
  final Color accentText;
  final Color green;
  final Color greenText;
  final Color amber;
  final Color amberText;
  final Color purple;
  final Color purpleText;
  final Color danger;
  final Color dangerText;

  bool get isDark => brightness == Brightness.dark;
  Color get badgeNeutral => isDark ? bgHover : const Color(0xFFF2F4F7);
  Color get iconMuted => isDark ? textMuted : const Color(0xFF9CA3AF);
  Color get borderFocus => accent;
  Color get focusHalo => accent.withValues(alpha: .19);
  Color get accentFg =>
      isDark && accent == obsidian.accent ? obsidian.bgShell : porcelain.bgCard;
  Color get primaryHover => Color.lerp(primary, primaryFg, .10)!;
  Color get highlight => isDark ? glassText.withValues(alpha: .055) : clear;
  Color get shadow => glassBase.withValues(alpha: isDark ? .30 : .13);
  List<BoxShadow> get elevation => [
    BoxShadow(color: shadow, blurRadius: 16, offset: const Offset(0, 4)),
  ];

  static const line = 1.0;
  static const clear = Color(0x00000000);
  static const videoBackdrop = Color(0xFF000000);
  static const glassBase = Color(0xFF09090B);
  static const glassBackground = Color(0xBD09090B);
  static const glassBorder = Color(0x24FFFFFF);
  static const glassText = Color(0xFFFAFAFA);
  static const switchThumb = Color(0xFFFFFFFF);

  static NexDeskPalette resolve(Brightness brightness) =>
      brightness == Brightness.dark ? obsidian : porcelain;

  static const obsidian = NexDeskPalette(
    brightness: Brightness.dark,
    bgShell: Color(0xFF09090B),
    bgSidebar: Color(0xFF0C0C0F),
    bgSurface: Color(0xFF111114),
    bgCard: Color(0xFF141418),
    bgElevated: Color(0xFF1A1A20),
    bgSubtle: Color(0xFF18181D),
    bgHover: Color(0x0EFFFFFF),
    bgActive: Color(0x17FFFFFF),
    border: Color(0x14FFFFFF),
    borderStrong: Color(0x24FFFFFF),
    text: Color(0xFFFAFAFA),
    textSecondary: Color(0xFFA1A1AA),
    textMuted: Color(0xFF71717A),
    primary: Color(0xFFFAFAFA),
    primaryFg: Color(0xFF09090B),
    accent: Color(0xFF3B82F6),
    accentHover: Color(0xFF2563EB),
    accentSoft: Color(0x243B82F6),
    accentText: Color(0xFF60A5FA),
    green: Color(0xFF10B981),
    greenText: Color(0xFF34D399),
    amber: Color(0xFFF59E0B),
    amberText: Color(0xFFFBBF24),
    purple: Color(0xFF8B5CF6),
    purpleText: Color(0xFFA78BFA),
    danger: Color(0xFFF43F5E),
    dangerText: Color(0xFFFB7185),
  );

  static const porcelain = NexDeskPalette(
    brightness: Brightness.light,
    bgShell: Color(0xFFFFFFFF),
    bgSidebar: Color(0xFFF4F6FA),
    bgSurface: Color(0xFFFFFFFF),
    bgCard: Color(0xFFFFFFFF),
    bgElevated: Color(0xFFFFFFFF),
    bgSubtle: Color(0xFFF5F7FA),
    bgHover: Color(0x0A1677FF),
    bgActive: Color(0xFFEEF4FF),
    border: Color(0xFFE8EDF4),
    borderStrong: Color(0xFFD7DFEA),
    text: Color(0xFF1D2129),
    textSecondary: Color(0xFF4E5969),
    textMuted: Color(0xFF86909C),
    primary: Color(0xFF18181B),
    primaryFg: Color(0xFFFAFAFA),
    accent: Color(0xFF1677FF),
    accentHover: Color(0xFF0958D9),
    accentSoft: Color(0xFFEBF3FF),
    accentText: Color(0xFF1677FF),
    green: Color(0xFF059669),
    greenText: Color(0xFF047857),
    amber: Color(0xFFD97706),
    amberText: Color(0xFFB45309),
    purple: Color(0xFF7C3AED),
    purpleText: Color(0xFF6D28D9),
    danger: Color(0xFFE11D48),
    dangerText: Color(0xFFBE123C),
  );

  @override
  NexDeskPalette copyWith({
    Brightness? brightness,
    Color? bgShell,
    Color? bgSidebar,
    Color? bgSurface,
    Color? bgCard,
    Color? bgElevated,
    Color? bgSubtle,
    Color? bgHover,
    Color? bgActive,
    Color? border,
    Color? borderStrong,
    Color? text,
    Color? textSecondary,
    Color? textMuted,
    Color? primary,
    Color? primaryFg,
    Color? accent,
    Color? accentHover,
    Color? accentSoft,
    Color? accentText,
    Color? green,
    Color? greenText,
    Color? amber,
    Color? amberText,
    Color? purple,
    Color? purpleText,
    Color? danger,
    Color? dangerText,
  }) => NexDeskPalette(
    brightness: brightness ?? this.brightness,
    bgShell: bgShell ?? this.bgShell,
    bgSidebar: bgSidebar ?? this.bgSidebar,
    bgSurface: bgSurface ?? this.bgSurface,
    bgCard: bgCard ?? this.bgCard,
    bgElevated: bgElevated ?? this.bgElevated,
    bgSubtle: bgSubtle ?? this.bgSubtle,
    bgHover: bgHover ?? this.bgHover,
    bgActive: bgActive ?? this.bgActive,
    border: border ?? this.border,
    borderStrong: borderStrong ?? this.borderStrong,
    text: text ?? this.text,
    textSecondary: textSecondary ?? this.textSecondary,
    textMuted: textMuted ?? this.textMuted,
    primary: primary ?? this.primary,
    primaryFg: primaryFg ?? this.primaryFg,
    accent: accent ?? this.accent,
    accentHover: accentHover ?? this.accentHover,
    accentSoft: accentSoft ?? this.accentSoft,
    accentText: accentText ?? this.accentText,
    green: green ?? this.green,
    greenText: greenText ?? this.greenText,
    amber: amber ?? this.amber,
    amberText: amberText ?? this.amberText,
    purple: purple ?? this.purple,
    purpleText: purpleText ?? this.purpleText,
    danger: danger ?? this.danger,
    dangerText: dangerText ?? this.dangerText,
  );

  @override
  NexDeskPalette lerp(NexDeskPalette? other, double t) {
    if (other == null || identical(this, other)) return this;
    return NexDeskPalette(
      brightness: t < .5 ? brightness : other.brightness,
      bgShell: Color.lerp(bgShell, other.bgShell, t)!,
      bgSidebar: Color.lerp(bgSidebar, other.bgSidebar, t)!,
      bgSurface: Color.lerp(bgSurface, other.bgSurface, t)!,
      bgCard: Color.lerp(bgCard, other.bgCard, t)!,
      bgElevated: Color.lerp(bgElevated, other.bgElevated, t)!,
      bgSubtle: Color.lerp(bgSubtle, other.bgSubtle, t)!,
      bgHover: Color.lerp(bgHover, other.bgHover, t)!,
      bgActive: Color.lerp(bgActive, other.bgActive, t)!,
      border: Color.lerp(border, other.border, t)!,
      borderStrong: Color.lerp(borderStrong, other.borderStrong, t)!,
      text: Color.lerp(text, other.text, t)!,
      textSecondary: Color.lerp(textSecondary, other.textSecondary, t)!,
      textMuted: Color.lerp(textMuted, other.textMuted, t)!,
      primary: Color.lerp(primary, other.primary, t)!,
      primaryFg: Color.lerp(primaryFg, other.primaryFg, t)!,
      accent: Color.lerp(accent, other.accent, t)!,
      accentHover: Color.lerp(accentHover, other.accentHover, t)!,
      accentSoft: Color.lerp(accentSoft, other.accentSoft, t)!,
      accentText: Color.lerp(accentText, other.accentText, t)!,
      green: Color.lerp(green, other.green, t)!,
      greenText: Color.lerp(greenText, other.greenText, t)!,
      amber: Color.lerp(amber, other.amber, t)!,
      amberText: Color.lerp(amberText, other.amberText, t)!,
      purple: Color.lerp(purple, other.purple, t)!,
      purpleText: Color.lerp(purpleText, other.purpleText, t)!,
      danger: Color.lerp(danger, other.danger, t)!,
      dangerText: Color.lerp(dangerText, other.dangerText, t)!,
    );
  }
}

extension NexDeskPaletteContext on BuildContext {
  NexDeskPalette get nd {
    final theme = Theme.of(this);
    return theme.extension<NexDeskPalette>() ??
        NexDeskPalette.resolve(theme.brightness);
  }
}
