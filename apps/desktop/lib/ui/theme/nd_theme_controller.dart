import 'package:flutter/material.dart';

import '../../settings/workspace_preferences.dart';

/// The shell supplies preferences once the store has acknowledged a write.
final class NdThemeController extends ValueNotifier<ThemeMode> {
  NdThemeController([
    WorkspacePreferences initial = const WorkspacePreferences(),
  ]) : super(initial.themeMode);

  void apply(WorkspacePreferences preferences) {
    value = preferences.themeMode;
  }
}
