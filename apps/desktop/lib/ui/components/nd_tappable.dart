import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

/// Shared pointer, keyboard, and accessibility behavior for desktop controls.
///
/// The builder receives [WidgetState.focused] only when a focus ring should
/// be drawn. The control can retain actual focus after the ring is hidden.
class NdTappable extends StatefulWidget {
  const NdTappable({
    super.key,
    required this.onPressed,
    required this.builder,
    this.focusNode,
    this.onFocusChange,
    this.onKeyEvent,
    this.focusable = true,
    this.requestFocusOnTap = false,
    this.bounceTween,
    this.semanticLabel,
    this.button = true,
    this.selected,
    this.checked,
    this.toggled,
    this.expanded,
    this.inMutuallyExclusiveGroup,
  });

  final VoidCallback? onPressed;
  final Widget Function(BuildContext, Set<WidgetState>) builder;
  final FocusNode? focusNode;
  final ValueChanged<bool>? onFocusChange;
  final FocusOnKeyEventCallback? onKeyEvent;
  final bool focusable, requestFocusOnTap, button;
  final Tween<double>? bounceTween;
  final String? semanticLabel;
  final bool? selected, checked, toggled, expanded, inMutuallyExclusiveGroup;

  @override
  State<NdTappable> createState() => _NdTappableState();
}

class _NdTappableState extends State<NdTappable> {
  static final _input = _FocusInput();

  final _ownedFocus = FocusNode();
  final _states = WidgetStatesController();
  LogicalKeyboardKey? _activationKey;
  bool _pointerPressed = false;
  bool _hovered = false;

  FocusNode get _focus => widget.focusNode ?? _ownedFocus;
  bool get _enabled => widget.onPressed != null;
  bool get _canFocus => _enabled && widget.focusable;

  @override
  void initState() {
    super.initState();
    _input.addListener(_updateFocus);
    _updateSelection();
  }

  @override
  void didUpdateWidget(NdTappable oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!_enabled ||
        !widget.focusable ||
        oldWidget.focusNode != widget.focusNode) {
      _activationKey = null;
    }
    if (!_enabled) _pointerPressed = false;
    _updateSelection();
  }

  @override
  void dispose() {
    _input.removeListener(_updateFocus);
    _states.dispose();
    _ownedFocus.dispose();
    super.dispose();
  }

  void _updateSelection() {
    _states.update(WidgetState.disabled, !_enabled);
    _states.update(WidgetState.selected, widget.selected == true);
    _states.update(WidgetState.hovered, _enabled && _hovered);
    _updatePressed();
    _updateFocus();
  }

  void _updateFocus() => _states.update(
    WidgetState.focused,
    _canFocus && _focus.hasPrimaryFocus && _input.showOutline,
  );

  void _focusChanged(bool focused) {
    if (!focused) {
      _activationKey = null;
      _updatePressed();
    }
    _updateFocus();
    widget.onFocusChange?.call(focused);
  }

  void _hover(bool hovered) {
    _hovered = hovered;
    _states.update(WidgetState.hovered, _enabled && hovered);
  }

  void _press(bool pressed) {
    _pointerPressed = pressed;
    _updatePressed();
  }

  void _updatePressed() => _states.update(
    WidgetState.pressed,
    _enabled && (_pointerPressed || _activationKey != null),
  );

  void _tap() {
    if (_canFocus && widget.requestFocusOnTap) _focus.requestFocus();
    widget.onPressed?.call();
  }

  KeyEventResult _key(FocusNode node, KeyEvent event) {
    if (!_canFocus) return KeyEventResult.ignored;
    final result = widget.onKeyEvent?.call(node, event);
    if (result != null && result != KeyEventResult.ignored) return result;
    final key = event.logicalKey;
    if (key != LogicalKeyboardKey.enter &&
        key != LogicalKeyboardKey.numpadEnter &&
        key != LogicalKeyboardKey.space) {
      return KeyEventResult.ignored;
    }
    if (event is KeyDownEvent && !event.synthesized) {
      _activationKey ??= key;
      _updatePressed();
    } else if (event is KeyUpEvent && _activationKey == key) {
      _activationKey = null;
      _updatePressed();
      if (!event.synthesized) widget.onPressed?.call();
    }
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) => Semantics(
    button: widget.button,
    enabled: _enabled,
    label: widget.semanticLabel,
    selected: widget.selected,
    checked: widget.checked,
    toggled: widget.toggled,
    expanded: widget.expanded,
    inMutuallyExclusiveGroup: widget.inMutuallyExclusiveGroup,
    onTap: _enabled ? _tap : null,
    child: Focus(
      focusNode: _focus,
      canRequestFocus: _canFocus,
      skipTraversal: !_canFocus,
      onFocusChange: _focusChanged,
      onKeyEvent: _key,
      child: MouseRegion(
        cursor: _enabled
            ? SystemMouseCursors.click
            : SystemMouseCursors.forbidden,
        onEnter: (_) => _hover(true),
        onExit: (_) => _hover(false),
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          excludeFromSemantics: true,
          onTap: _enabled ? _tap : null,
          onTapDown: _enabled ? (_) => _press(true) : null,
          onTapUp: _enabled ? (_) => _press(false) : null,
          onTapCancel: _enabled ? () => _press(false) : null,
          child: ListenableBuilder(
            listenable: _states,
            builder: (context, _) {
              final states = _states.value;
              final child = widget.builder(context, states);
              final bounce = widget.bounceTween;
              if (bounce == null) return child;
              final scale = states.contains(WidgetState.pressed)
                  ? bounce.end!
                  : bounce.begin!;
              return TweenAnimationBuilder<double>(
                tween: Tween(begin: bounce.begin, end: scale),
                duration: const Duration(milliseconds: 100),
                curve: Curves.easeOutCubic,
                builder: (_, value, child) => Transform.scale(
                  scale: value,
                  transformHitTests: false,
                  child: child,
                ),
                child: child,
              );
            },
          ),
        ),
      ),
    ),
  );
}

class _FocusInput extends ChangeNotifier {
  bool _keyboard = true;

  bool get showOutline =>
      _keyboard &&
      FocusManager.instance.highlightMode == FocusHighlightMode.traditional;

  @override
  void addListener(VoidCallback listener) {
    if (!hasListeners) {
      _keyboard = true;
      GestureBinding.instance.pointerRouter.addGlobalRoute(_pointer);
      FocusManager.instance
        ..addHighlightModeListener(_highlightChanged)
        ..addEarlyKeyEventHandler(_key);
    }
    super.addListener(listener);
  }

  @override
  void removeListener(VoidCallback listener) {
    super.removeListener(listener);
    if (!hasListeners) {
      GestureBinding.instance.pointerRouter.removeGlobalRoute(_pointer);
      FocusManager.instance
        ..removeHighlightModeListener(_highlightChanged)
        ..removeEarlyKeyEventHandler(_key);
    }
  }

  void _highlightChanged(FocusHighlightMode _) => notifyListeners();

  // Flutter's traditional mode also covers mouse input. Track the last
  // pointer press separately so that mouse focus cannot draw a keyboard ring.
  void _pointer(PointerEvent event) {
    if (event is PointerDownEvent) _setKeyboard(false);
  }

  KeyEventResult _key(KeyEvent event) {
    if (event is KeyDownEvent && !event.synthesized) _setKeyboard(true);
    return KeyEventResult.ignored;
  }

  void _setKeyboard(bool value) {
    if (_keyboard == value) return;
    _keyboard = value;
    notifyListeners();
  }
}
