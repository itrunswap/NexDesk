import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../assist/assist_page.dart';
import '../connection/desktop_settings.dart';
import '../connection/device_id.dart';
import '../connection/password_policy.dart';
import '../connection/target_validator.dart';
import '../lan/connection_password.dart';
import '../lan/native_desktop.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';

typedef QuickConnectTarget = ({AssistTarget? input, RecentDevice? recent});

class QuickConnectDialog extends StatefulWidget {
  const QuickConnectDialog({
    super.key,
    required this.devices,
    required this.validator,
    required this.port,
  });

  final List<RecentDevice> devices;
  final TargetValidator? validator;
  final int port;

  @override
  State<QuickConnectDialog> createState() => _QuickConnectDialogState();
}

class _QuickConnectDialogState extends State<QuickConnectDialog> {
  final _id = TextEditingController();
  final _ip = TextEditingController();
  final _password = TextEditingController();
  late final _port = TextEditingController(text: widget.port.toString());
  bool _lan = false;
  bool _security = false;

  AssistTarget? get _target {
    final validator = widget.validator;
    if (validator == null || !isSecurityPassword(_password.text)) {
      return null;
    }
    if (!_lan) {
      final id = _id.text.replaceAll(' ', '');
      if (id.length != 9 || validator.checkDeviceId(id) != null) return null;
      return (
        lan: false,
        address: id,
        port: '0',
        code: _password.text,
        security: _security,
        remember: null,
      );
    }
    final endpoint = LanTarget.fromInput(
      _ip.text.trim(),
      int.tryParse(_port.text) ?? widget.port,
    );
    if (validator.checkLan(endpoint.address, endpoint.port) != null) {
      return null;
    }
    return (
      lan: true,
      address: endpoint.address,
      port: endpoint.port,
      code: _password.text,
      security: _security,
      remember: null,
    );
  }

  void _submit() {
    if (_target case final target?) {
      Navigator.pop<QuickConnectTarget>(context, (input: target, recent: null));
    }
  }

  @override
  void dispose() {
    _id.dispose();
    _ip.dispose();
    _port.dispose();
    _password.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => NdModal(
    title: '快速连接设备',
    width: 416,
    actions: [
      NdButton(
        variant: NdButtonVariant.ghost,
        onPressed: () => Navigator.pop(context),
        child: const Text('取消'),
      ),
      NdButton(
        variant: NdButtonVariant.primary,
        onPressed: _target == null ? null : _submit,
        child: const Text('连接并加入屏幕墙'),
      ),
    ],
    child: SizedBox(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: NdSpace.md,
        children: [
          if (widget.devices.isNotEmpty)
            NdSelect<RecentDevice?>(
              label: '选择近期设备',
              value: null,
              options: {
                null: '选择设备',
                for (final device in widget.devices)
                  device: formatDeviceId(device.label),
              },
              onChanged: (device) {
                if (device != null) {
                  Navigator.pop<QuickConnectTarget>(context, (
                    input: null,
                    recent: device,
                  ));
                }
              },
            ),
          Align(
            alignment: Alignment.centerLeft,
            child: NdSegmented<bool>(
              value: _lan,
              options: const {false: '设备 ID', true: '局域网直连'},
              onChanged: (lan) {
                if (lan == _lan) return;
                setState(() {
                  _password.clear();
                  _lan = lan;
                  _security = false;
                });
              },
            ),
          ),
          if (_lan)
            Row(
              spacing: NdSpace.sm,
              children: [
                Expanded(child: _field(_ip, '局域网 IP', max: 100)),
                SizedBox(
                  width: 92,
                  child: _field(_port, '端口', max: 5, digits: true),
                ),
              ],
            )
          else
            _field(_id, '设备识别码', max: 11),
          NdInput(
            controller: _password,
            inputFormatters: [LengthLimitingTextInputFormatter(24)],
            mono: true,
            obscureText: true,
            enableSuggestions: false,
            autocorrect: false,
            label: '临时密码或安全密码',
            onChanged: (_) => setState(() {}),
            onSubmitted: (_) => _submit(),
          ),
          if (isTemporaryPassword(_password.text))
            SecurityPasswordChoice(
              value: _security,
              onChanged: (value) => setState(() => _security = value),
            ),
        ],
      ),
    ),
  );

  Widget _field(
    TextEditingController controller,
    String label, {
    required int max,
    bool digits = false,
  }) => NdInput(
    controller: controller,
    textInputAction: TextInputAction.next,
    label: label,
    inputFormatters: [
      if (digits) FilteringTextInputFormatter.digitsOnly,
      LengthLimitingTextInputFormatter(max),
    ],
    onChanged: (_) => setState(() {}),
  );
}
