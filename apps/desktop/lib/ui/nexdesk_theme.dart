import 'package:flutter/material.dart';

import 'theme/nd_theme.dart';

export 'theme/nd_theme.dart';

/// Compatibility for pages being migrated to the new components separately.
ThemeData nexdeskTheme(Brightness brightness) => buildNexDeskTheme(brightness);

abstract final class NexDeskTokens {
  static const radiusSm = NdRadius.sm;
  static const radiusMd = NdRadius.md;
  static const radiusLg = NdRadius.lg;

  static Color accentBorder(BuildContext context) => context.nd.borderFocus;
  static Color online(BuildContext context) => context.nd.greenText;
  static Color quiet(BuildContext context) => context.nd.textMuted;
  static Color blue(BuildContext context) => context.nd.accentText;
  static Color accentWash(BuildContext context) => context.nd.accentSoft;
}
