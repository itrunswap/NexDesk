import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../connection/password_policy.dart';
import '../connection/session_permissions.dart';

final class ConnectionPassword {
  const ConnectionPassword({
    required this.code,
    required this.control,
    required this.remember,
    required this.stored,
    required this.capabilities,
    this.deviceAuthorization = false,
    this.security = false,
  });

  factory ConnectionPassword.request({
    required DesktopPermissions permissions,
    required bool offersCollaboration,
    String code = '',
    bool remember = false,
    bool stored = false,
    bool security = false,
  }) => ConnectionPassword(
    code: stored ? '' : code,
    control: permissions.outgoing.control,
    remember: remember || stored,
    stored: stored,
    security: !stored && (security || !isTemporaryPassword(code)),
    capabilities: offersCollaboration
        ? permissions.outgoing.effectiveCapabilities
        : 0,
    deviceAuthorization: offersCollaboration && permissions.deviceAuthorization,
  );

  final String code;
  final bool control, remember, stored;
  final bool deviceAuthorization;
  final bool security;
  final int capabilities;
}

Future<ConnectionPassword?> askConnectionPassword(
  BuildContext context, {
  required String target,
  required bool saved,
  required bool offersCollaboration,
  bool allowRemember = true,
  DesktopPermissions permissions = const DesktopPermissions(),
}) => showDialog<ConnectionPassword>(
  context: context,
  builder: (_) => _PasswordDialog(
    target: target,
    saved: saved && allowRemember,
    allowRemember: allowRemember,
    offersCollaboration: offersCollaboration,
    permissions: permissions,
  ),
);

class _PasswordDialog extends StatefulWidget {
  const _PasswordDialog({
    required this.target,
    required this.saved,
    required this.offersCollaboration,
    required this.allowRemember,
    required this.permissions,
  });

  final String target;
  final bool saved, offersCollaboration, allowRemember;
  final DesktopPermissions permissions;

  @override
  State<_PasswordDialog> createState() => _PasswordDialogState();
}

class _PasswordDialogState extends State<_PasswordDialog> {
  final _code = TextEditingController();
  final _focus = FocusNode();
  late bool _stored = widget.saved;
  late bool _remember = widget.saved;
  bool _obscure = true;
  bool _security = false;
  bool get _valid => _stored || isSecurityPassword(_code.text);

  void _submit() {
    if (!_valid) return;
    Navigator.pop(
      context,
      ConnectionPassword.request(
        permissions: widget.permissions,
        offersCollaboration: widget.offersCollaboration,
        code: _code.text,
        remember: widget.allowRemember && _remember,
        stored: _stored,
        security: _security,
      ),
    );
  }

  @override
  void dispose() {
    _code.dispose();
    _focus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: const Text('输入连接密码'),
    scrollable: true,
    content: SizedBox(
      width: 360,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(widget.target, style: Theme.of(context).textTheme.bodySmall),
          const SizedBox(height: 14),
          if (_stored)
            Wrap(
              spacing: 8,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                const Text('使用已保存的密码'),
                TextButton(
                  onPressed: () {
                    setState(() => _stored = false);
                    _focus.requestFocus();
                  },
                  child: const Text('重新输入'),
                ),
              ],
            ),
          if (!_stored) ...[
            TextField(
              key: const ValueKey('connection-password'),
              controller: _code,
              focusNode: _focus,
              autofocus: true,
              obscureText: _obscure,
              textInputAction: TextInputAction.go,
              autocorrect: false,
              enableSuggestions: false,
              inputFormatters: [LengthLimitingTextInputFormatter(24)],
              decoration: InputDecoration(
                labelText: '临时密码或安全密码',
                suffixIcon: IconButton(
                  tooltip: _obscure ? '显示输入的密码' : '隐藏输入的密码',
                  onPressed: () {
                    setState(() => _obscure = !_obscure);
                    _focus.requestFocus();
                  },
                  icon: Icon(
                    _obscure
                        ? Icons.visibility_outlined
                        : Icons.visibility_off_outlined,
                  ),
                ),
              ),
              onChanged: (_) => setState(() {}),
              onSubmitted: (_) => _submit(),
            ),
            if (isTemporaryPassword(_code.text))
              SecurityPasswordChoice(
                value: _security,
                onChanged: (value) => setState(() => _security = value),
              ),
            if (widget.allowRemember)
              CheckboxListTile(
                contentPadding: EdgeInsets.zero,
                controlAffinity: ListTileControlAffinity.leading,
                title: const Text('记住密码'),
                value: _remember,
                onChanged: (value) => setState(() => _remember = value == true),
              ),
            if (widget.saved)
              Align(
                alignment: Alignment.centerLeft,
                child: TextButton(
                  onPressed: () => setState(() => _stored = true),
                  child: const Text('改用已保存的密码'),
                ),
              ),
          ],
          Text(
            widget.permissions.outgoing.control ? '将请求远程控制' : '将请求观看桌面',
            style: Theme.of(context).textTheme.bodySmall,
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
        onPressed: _valid ? _submit : null,
        child: const Text('确认连接'),
      ),
    ],
  );
}

class SecurityPasswordChoice extends StatelessWidget {
  const SecurityPasswordChoice({
    super.key,
    required this.value,
    required this.onChanged,
  });

  final bool value;
  final ValueChanged<bool>? onChanged;

  @override
  Widget build(BuildContext context) => Align(
    alignment: Alignment.centerLeft,
    child: FilterChip(
      label: const Text('用安全密码验证'),
      selected: value,
      onSelected: onChanged,
    ),
  );
}
