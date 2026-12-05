import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

abstract final class NdSpace {
  static const xs = 4.0;
  static const sm = 8.0;
  static const md = 12.0;
  static const lg = 16.0;
  static const xl = 20.0;
  static const xxl = 24.0;
}

abstract final class NdRadius {
  static const sm = 6.0;
  static const md = 8.0;
  static const filled = 10.0;
  static const lg = 12.0;
}

abstract final class NdMotion {
  static const feedback = Duration(milliseconds: 120);
  static const selection = Duration(milliseconds: 150);
  static const toggle = Duration(milliseconds: 160);
  static const toast = Duration(milliseconds: 2600);
  static const ease = Curves.easeOut;
  static const slide = Curves.easeOutCubic;
}

typedef NdFontStack = ({
  String family,
  List<String> fallback,
  List<String> monospace,
});

abstract final class NdFonts {
  static const latin = 'Inter';
  static const chinese = 'HarmonyOS Sans SC';

  static const _preferredFamilies = ['MiSans', chinese, 'HarmonyOS_Sans_SC'];

  /// Flutter registers the fonts listed in the manifest with each engine.
  static Future<String?> bundledFamily({AssetBundle? bundle}) async {
    try {
      final manifest = jsonDecode(
        await (bundle ?? rootBundle).loadString('FontManifest.json'),
      );
      if (manifest is! List) return null;
      final families = {
        for (final entry in manifest.whereType<Map<String, Object?>>())
          if (entry['family'] case final String family)
            if (entry['fonts'] case final List faces when faces.isNotEmpty)
              family,
      };
      return _preferredFamilies.where(families.contains).firstOrNull;
    } on FlutterError {
      return null;
    } on FormatException {
      return null;
    }
  }

  static NdFontStack of(TargetPlatform platform, {String? bundledFamily}) {
    final system = switch (platform) {
      TargetPlatform.windows => const (
        family: 'Noto Sans SC',
        fallback: ['Microsoft YaHei UI', 'Segoe UI'],
        monospace: ['Cascadia Mono', 'JetBrains Mono', 'Consolas'],
      ),
      TargetPlatform.macOS => const (
        family: '.AppleSystemUIFont',
        fallback: ['PingFang SC'],
        monospace: ['SF Mono', 'Menlo'],
      ),
      _ => const (
        family: 'Noto Sans CJK SC',
        fallback: ['Ubuntu', 'Cantarell'],
        monospace: ['JetBrains Mono', 'DejaVu Sans Mono'],
      ),
    };
    return (
      family: latin,
      fallback: [bundledFamily ?? chinese, system.family, ...system.fallback],
      monospace: system.monospace,
    );
  }
}

abstract final class NdTextStyle {
  static const _fontFallback = [
    NdFonts.chinese,
    'Microsoft YaHei UI',
    'Segoe UI',
    'PingFang SC',
    'Noto Sans CJK SC',
  ];
  static const _tabularFigures = [FontFeature.tabularFigures()];
  static const tnum = TextStyle(fontFeatures: _tabularFigures);
  static TextStyle get mono => monospace(defaultTargetPlatform);

  /// Resolves typography while retaining the context's configured font stack.
  static TextStyle inheritFont(BuildContext context, TextStyle style) {
    final inherited = DefaultTextStyle.of(context).style;
    return inherited.merge(
      style.copyWith(
        fontFamily: inherited.fontFamily,
        fontFamilyFallback: inherited.fontFamilyFallback,
      ),
    );
  }

  static TextStyle monospace(TargetPlatform platform) {
    final fonts = NdFonts.of(platform).monospace;
    return tnum.copyWith(
      fontFamily: fonts.first,
      fontFamilyFallback: [...fonts.sublist(1), ..._fontFallback],
    );
  }

  static const title = TextStyle(
    fontFamily: NdFonts.latin,
    fontFamilyFallback: _fontFallback,
    fontSize: 18,
    fontWeight: FontWeight.w600,
    height: 1.25,
  );
  static const identifier = TextStyle(
    fontFamily: NdFonts.latin,
    fontFamilyFallback: _fontFallback,
    fontSize: 24,
    fontWeight: FontWeight.w400,
    letterSpacing: 0.4,
    height: 1.25,
    fontFeatures: _tabularFigures,
  );
  static const heading = TextStyle(
    fontFamily: NdFonts.latin,
    fontFamilyFallback: _fontFallback,
    fontSize: 14,
    fontWeight: FontWeight.w600,
  );
  static const body = TextStyle(
    fontFamily: NdFonts.latin,
    fontFamilyFallback: _fontFallback,
    fontSize: 13.5,
    height: 1.4,
    fontWeight: FontWeight.w400,
  );
  static const label = TextStyle(
    fontFamily: NdFonts.latin,
    fontFamilyFallback: _fontFallback,
    fontSize: 13.5,
    height: 1.3,
    fontWeight: FontWeight.w400,
  );
  static const button = TextStyle(
    fontFamily: NdFonts.latin,
    fontFamilyFallback: _fontFallback,
    fontSize: 13.5,
    height: 1.3,
    fontWeight: FontWeight.w500,
  );
  static const caption = TextStyle(
    fontFamily: NdFonts.latin,
    fontFamilyFallback: _fontFallback,
    fontSize: 12.5,
    height: 1.35,
    fontWeight: FontWeight.w400,
  );
  static const tableHeader = TextStyle(
    fontFamily: NdFonts.latin,
    fontFamilyFallback: _fontFallback,
    fontSize: 11.5,
    fontWeight: FontWeight.w600,
  );
}
