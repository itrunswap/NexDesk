import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../assist/assist_page.dart';
import '../connection/desktop_settings.dart';
import '../connection/password_policy.dart';
import '../connection/target_validator.dart';
import '../lan/connection_password.dart';
import '../lan/native_desktop.dart';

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
  Widget build(BuildContext context) => AlertDialog(
    title: const Text('快速连接设备'),
    scrollable: true,
    content: SizedBox(
      width: 390,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: 12,
        children: [
          if (widget.devices.isNotEmpty)
            DropdownButtonFormField<RecentDevice>(
              isExpanded: true,
              decoration: const InputDecoration(labelText: '选择近期设备'),
              items: [
                for (final device in widget.devices)
                  DropdownMenuItem(
                    value: device,
                    child: Text(device.label, overflow: TextOverflow.ellipsis),
                  ),
              ],
              onChanged: (device) {
                if (device != null) {
                  Navigator.pop<QuickConnectTarget>(context, (
                    input: null,
                    recent: device,
                  ));
                }
              },
            ),
          Wrap(
            spacing: 8,
            children: [
              for (final (lan, label) in [(false, '设备 ID'), (true, '局域网直连')])
                ChoiceChip(
                  label: Text(label),
                  selected: _lan == lan,
                  onSelected: (selected) {
                    if (selected && _lan != lan) {
                      setState(() {
                        _password.clear();
                        _lan = lan;
                        _security = false;
                      });
                    }
                  },
                ),
            ],
          ),
          if (_lan)
            Row(
              spacing: 10,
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
          TextField(
            controller: _password,
            maxLength: 24,
            obscureText: true,
            enableSuggestions: false,
            autocorrect: false,
            decoration: const InputDecoration(
              labelText: '临时密码或安全密码',
              counterText: '',
            ),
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
    actions: [
      TextButton(
        onPressed: () => Navigator.pop(context),
        child: const Text('取消'),
      ),
      FilledButton(
        onPressed: _target == null ? null : _submit,
        child: const Text('连接并加入屏幕墙'),
      ),
    ],
  );

  Widget _field(
    TextEditingController controller,
    String label, {
    required int max,
    bool digits = false,
  }) => TextField(
    controller: controller,
    textInputAction: TextInputAction.next,
    maxLength: max,
    inputFormatters: digits ? [FilteringTextInputFormatter.digitsOnly] : null,
    decoration: InputDecoration(labelText: label, counterText: ''),
    onChanged: (_) => setState(() {}),
  );
}
