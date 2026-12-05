import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'components/nd_icons.dart';
import 'components/nd_tappable.dart';
import 'theme/nd_theme.dart';

/// The Windows main window delegates dragging and window state to Win32.
class WindowTitleBar extends StatefulWidget {
  const WindowTitleBar({super.key, required this.sidebarWidth});

  final double sidebarWidth;

  @override
  State<WindowTitleBar> createState() => _WindowTitleBarState();
}

class _WindowTitleBarState extends State<WindowTitleBar> {
  static const _channel = MethodChannel('dev.nexdesk/window');
  bool _maximized = false;
  bool _receivedWindowState = false;

  @override
  void initState() {
    super.initState();
    _channel.setMethodCallHandler(_onWindowMessage);
    unawaited(_readInitialState());
  }

  Future<bool?> _invoke(String method) async {
    try {
      return await _channel.invokeMethod<bool>(method);
    } on MissingPluginException {
      return null;
    } on PlatformException {
      return null;
    }
  }

  Future<void> _readInitialState() async {
    final maximized = await _invoke('isMaximized');
    if (mounted &&
        !_receivedWindowState &&
        maximized != null &&
        maximized != _maximized) {
      setState(() => _maximized = maximized);
    }
  }

  Future<void> _onWindowMessage(MethodCall call) async {
    if (call.arguments case final bool maximized
        when mounted && call.method == 'maximizedChanged') {
      _receivedWindowState = true;
      if (_maximized != maximized) setState(() => _maximized = maximized);
    }
  }

  @override
  void dispose() {
    _channel.setMethodCallHandler(null);
    super.dispose();
  }

  void _send(String method) => unawaited(_invoke(method));

  @override
  Widget build(BuildContext context) => SizedBox(
    height: 36,
    child: ColoredBox(
      color: context.nd.bgSurface,
      child: Row(
        children: [
          Expanded(
            child: GestureDetector(
              key: const ValueKey('window-drag-region'),
              behavior: HitTestBehavior.opaque,
              excludeFromSemantics: true,
              onPanStart: (_) => _send('startDrag'),
              onDoubleTap: () => _send('toggleMaximize'),
              child: Align(
                alignment: AlignmentDirectional.centerStart,
                child: SizedBox(
                  width: widget.sidebarWidth,
                  height: 36,
                  child: ColoredBox(color: context.nd.bgSidebar),
                ),
              ),
            ),
          ),
          _button(context, '最小化', NdGlyph.minimize, 'minimize'),
          _button(
            context,
            _maximized ? '还原窗口' : '最大化',
            _maximized ? NdGlyph.restore : NdGlyph.maximize,
            'toggleMaximize',
          ),
          _button(context, '关闭窗口', NdGlyph.close, 'close'),
        ],
      ),
    ),
  );

  Widget _button(
    BuildContext context,
    String label,
    NdGlyph glyph,
    String method,
  ) {
    final p = context.nd;
    return Tooltip(
      message: label,
      excludeFromSemantics: true,
      child: SizedBox(
        width: 44,
        height: 36,
        child: NdTappable(
          semanticLabel: label,
          onPressed: () => _send(method),
          builder: (context, states) => AnimatedContainer(
            duration: NdMotion.feedback,
            curve: NdMotion.ease,
            alignment: Alignment.center,
            decoration: BoxDecoration(
              color: states.contains(WidgetState.hovered)
                  ? (method == 'close'
                        ? p.danger.withValues(alpha: .12)
                        : p.bgHover)
                  : NexDeskPalette.clear,
              border: Border.all(
                color: states.contains(WidgetState.focused)
                    ? p.borderFocus
                    : NexDeskPalette.clear,
              ),
            ),
            child: NdIcon(glyph, size: 18, color: p.textSecondary),
          ),
        ),
      ),
    );
  }
}
