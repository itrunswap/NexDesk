import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../lan/native_collaboration.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import 'cascading_menu.dart';
import 'session_display_controller.dart';

class SessionVolumeMenu extends StatefulWidget {
  const SessionVolumeMenu({
    super.key,
    required this.session,
    required this.onOpenChanged,
  });

  final SessionDisplayController session;
  final ValueChanged<bool> onOpenChanged;

  @override
  State<SessionVolumeMenu> createState() => _SessionVolumeMenuState();
}

class _SessionVolumeMenuState extends State<SessionVolumeMenu> {
  int? _draft;
  int _lastAudible = 60;
  bool _saving = false;

  SessionDisplayController get _session => widget.session;
  bool get _available =>
      _session.displayAvailable &&
      _session.collaboration != null &&
      _session.allows(CollaborationCapability.audio);

  @override
  void didUpdateWidget(SessionVolumeMenu oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.session != widget.session) {
      _lastAudible = 60;
      _draft = null;
      _saving = false;
    }
    if (_session.volume > 0) _lastAudible = _session.volume;
  }

  Future<void> _apply(int level) async {
    if (_saving || !_available) return;
    final session = _session;
    if (session.volume > 0) _lastAudible = session.volume;
    setState(() {
      _saving = true;
      _draft = level;
    });
    try {
      await session.setVolume(level);
      if (mounted && _session == session && session.volume > 0) {
        _lastAudible = session.volume;
      }
    } on CollaborationIssue catch (error) {
      if (mounted) NdToastOverlay.show(context, error.message);
    } on PlatformException {
      if (mounted) NdToastOverlay.show(context, '无法调整远端音量。');
    } finally {
      if (mounted && _session == session) {
        setState(() {
          _saving = false;
          _draft = null;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final volume = _session.volume.clamp(0, 100);
    final value = (_draft ?? volume).clamp(0, 100);
    final editable = _available && !_saving;
    return NdMenu(
      width: 208,
      onOpenChanged: (open) {
        if (!open && !_saving && _draft != null) setState(() => _draft = null);
        widget.onOpenChanged(open);
      },
      anchor: (menu) => NdIconButton(
        tooltip: '音量与静音',
        icon: volume == 0
            ? Icons.volume_off_outlined
            : Icons.volume_up_outlined,
        size: NdButtonSize.sm,
        onPressed: _available ? menu.toggle : null,
      ),
      items: [
        Padding(
          padding: const EdgeInsets.fromLTRB(
            NdSpace.sm,
            NdSpace.sm,
            NdSpace.sm,
            0,
          ),
          child: Row(
            spacing: NdSpace.sm,
            children: [
              const Expanded(child: Text('远端音量', style: NdTextStyle.label)),
              Text(
                '$value%',
                style: NdTextStyle.caption.merge(NdTextStyle.tnum),
              ),
            ],
          ),
        ),
        NdSlider(
          min: 0,
          max: 100,
          divisions: 20,
          value: value.toDouble(),
          onChanged: editable
              ? (v) => setState(() => _draft = v.round())
              : null,
          onChangeEnd: editable ? (v) => _apply(v.round()) : null,
          semanticFormatterCallback: (v) => '${v.round()}%',
        ),
        NdMenuItem(
          '静音',
          icon: Icons.volume_off_outlined,
          toggle: volume == 0,
          onPressed: editable
              ? () => _apply(volume == 0 ? _lastAudible : 0)
              : null,
        ),
      ],
    );
  }
}
