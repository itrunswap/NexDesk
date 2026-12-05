import 'dart:io' show InternetAddress;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../connection/desktop_settings.dart';
import '../connection/device_id.dart';
import '../connection/password_policy.dart';
import '../connection/target_validator.dart';
import '../lan/connection_password.dart';
import '../lan/host_controller.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import '../ui/workspace_widgets.dart';
import 'connection_mode_menu.dart';

part 'assist_components.dart';

enum AssistMode { deviceId, lan }

typedef AssistTarget = ({
  bool lan,
  String address,
  String port,
  String code,
  bool security,
  bool? remember,
});

class AssistPage extends StatefulWidget {
  const AssistPage({
    super.key,
    required this.validator,
    required this.host,
    required this.connecting,
    required this.active,
    required this.onConnect,
    required this.onReceiverChanged,
    required this.onSettings,
    this.rememberPasswords = true,
  });

  final TargetValidator? validator;
  final HostController? host;
  final bool connecting, active, rememberPasswords;
  final Future<void> Function(AssistTarget) onConnect;
  final Future<void> Function(DesktopSettings) onReceiverChanged;
  final VoidCallback onSettings;

  @override
  State<AssistPage> createState() => _AssistPageState();
}

class _AssistPageState extends State<AssistPage> {
  final _id = TextEditingController();
  final _address = TextEditingController();
  late final _port = TextEditingController(
    text: (widget.validator?.defaultLanPort ?? 53980).toString(),
  );
  final _password = TextEditingController();
  final _targetFocus = FocusNode(debugLabel: 'remote assist target');
  final _passwordFocus = FocusNode(debugLabel: 'remote assist password');
  AssistMode _mode = AssistMode.deviceId;
  bool _localAddressVisible = false;
  bool _localPasswordVisible = false;
  bool _remotePasswordVisible = false;
  bool _remoteSecurity = false;
  bool _rotating = false;
  bool _rememberPassword = true;

  bool get _lan => _mode == AssistMode.lan;
  int get _defaultPort => widget.validator?.defaultLanPort ?? 53980;

  @override
  void initState() {
    super.initState();
    _targetFocus.addListener(_targetFocusChanged);
  }

  void _targetFocusChanged() {
    if (_lan && !_targetFocus.hasFocus) _commitLanEndpoint();
  }

  @override
  void didUpdateWidget(AssistPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.active && !widget.active) {
      _password.clear();
      _remoteSecurity = false;
      _localAddressVisible = _localPasswordVisible = _remotePasswordVisible =
          false;
    }
  }

  @override
  void dispose() {
    _targetFocus.removeListener(_targetFocusChanged);
    _id.dispose();
    _address.dispose();
    _port.dispose();
    _password.dispose();
    _targetFocus.dispose();
    _passwordFocus.dispose();
    super.dispose();
  }

  AssistTarget get _target {
    final lan = LanTarget.fromFields(_address.text, _port.text.trim());
    return (
      lan: _lan,
      address: _lan ? lan.address : _id.text.replaceAll(RegExp(r'\s'), ''),
      port: _lan ? lan.port : '',
      code: _password.text,
      security: _remoteSecurity,
      remember: widget.rememberPasswords && _rememberPassword,
    );
  }

  bool get _canConnect {
    final validator = widget.validator;
    if (validator == null ||
        widget.connecting ||
        !isSecurityPassword(_password.text)) {
      return false;
    }
    final target = _target;
    if (target.address.isEmpty || (target.lan && target.port.isEmpty)) {
      return false;
    }
    return target.lan
        ? validator.checkLan(target.address, target.port) == null
        : validator.checkDeviceId(target.address) == null;
  }

  void _select(AssistMode mode) {
    if (mode == _mode || widget.connecting) return;
    setState(() {
      _mode = mode;
      _password.clear();
      _remoteSecurity = false;
      _localAddressVisible = _localPasswordVisible = _remotePasswordVisible =
          false;
    });
  }

  void _commitLanEndpoint() {
    final parsed = LanTarget.fromFields(_address.text, '');
    final port = int.tryParse(parsed.port);
    if (port == null ||
        port < 1 ||
        port > 65535 ||
        !RegExp(r'^[0-9]{1,5}$').hasMatch(parsed.port) ||
        InternetAddress.tryParse(parsed.address) == null) {
      return;
    }
    setState(() {
      _address.value = TextEditingValue(
        text: parsed.address,
        selection: TextSelection.collapsed(offset: parsed.address.length),
      );
      _port.value = TextEditingValue(
        text: parsed.port,
        selection: TextSelection.collapsed(offset: parsed.port.length),
      );
    });
  }

  Future<void> _connect() async {
    if (!_canConnect) return;
    final target = _target;
    setState(() {
      _password.clear();
      _remoteSecurity = false;
      _remotePasswordVisible = false;
    });
    await widget.onConnect(target);
  }

  Future<void> _copy(String text, String label) async {
    try {
      await Clipboard.setData(ClipboardData(text: text));
      if (mounted) _notice('已复制$label。');
    } on PlatformException {
      if (mounted) _notice('无法复制到剪贴板。');
    }
  }

  void _notice(String message) => NdToastOverlay.show(context, message);

  Future<void> _pasteTarget(TextEditingController field) async {
    final mode = _mode;
    try {
      final text = (await Clipboard.getData(Clipboard.kTextPlain))?.text
          ?.trim();
      if (!mounted || mode != _mode || text == null || text.isEmpty) return;
      if (_lan) {
        if (text.length > 100) return;
        field.text = text;
        _commitLanEndpoint();
      } else {
        final value = text.replaceAll(RegExp(r'\s+'), ' ');
        if (!RegExp(r'^[0-9 ]{1,11}$').hasMatch(value)) return;
        field.text = value;
      }
      setState(() {});
      field.selection = TextSelection.collapsed(offset: field.text.length);
      _targetFocus.requestFocus();
    } on PlatformException {
      if (mounted) _notice('无法读取剪贴板。');
    }
  }

  Widget _targetAction(TextEditingController field) => _credentialAction(
    field.text.isEmpty ? NdGlyph.paste : NdGlyph.close,
    field.text.isEmpty ? '粘贴' : '清空输入',
    widget.connecting
        ? null
        : () {
            if (field.text.isEmpty) {
              _pasteTarget(field);
            } else {
              setState(field.clear);
              _targetFocus.requestFocus();
            }
          },
  );

  Future<void> _rotate(HostController host) async {
    final byId = !_lan;
    setState(() => _rotating = true);
    try {
      final issue = await host.changePassword(directory: byId);
      if (mounted) _notice(issue ?? '临时密码已更新。');
    } finally {
      if (mounted) setState(() => _rotating = false);
    }
  }

  @override
  Widget build(BuildContext context) => Align(
    alignment: AlignmentDirectional.topStart,
    child: ConstrainedBox(
      constraints: const BoxConstraints(maxWidth: 760 + 2 * NdSpace.xxl),
      child: WorkspacePage(
        title: '远程协助',
        actions: NdSegmented<AssistMode>(
          value: _mode,
          options: const {
            AssistMode.deviceId: '设备 ID',
            AssistMode.lan: '局域网直连',
          },
          onChanged: widget.connecting ? null : _select,
        ),
        child: LayoutBuilder(
          builder: (context, bounds) => Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: NdSpace.xxl,
            children: [_local(bounds.maxWidth), _remote(bounds.maxWidth)],
          ),
        ),
      ),
    ),
  );

  Widget _local(double width) {
    final host = widget.host;
    final settings = host?.settings;
    final enabled =
        settings != null &&
        (_lan ? settings.lanAllowed : !settings.idReceiveDisabled);
    final endpoint = _lan ? host?.endpoint : host?.directoryDevice;
    final securityOnly =
        host?.passwordMode(!_lan) == ConnectionPasswordMode.security;
    final code = enabled && !securityOnly
        ? (_lan ? host?.code : host?.directoryCode)
        : null;
    final lan = endpoint == null
        ? null
        : LanTarget.fromInput(endpoint, _defaultPort);
    final label = _lan ? '局域网地址' : '识别码';
    final localAddress = endpoint == null
        ? '—'
        : _lan
        ? _displayAddress(lan!.address, _localAddressVisible)
        : formatDeviceId(endpoint, maskMiddle: !_localAddressVisible);
    final split = width >= 568;
    final credentialWidth = split ? (width - 56) / 2 : width - 32;
    final stackActions = credentialWidth < 240;
    final addressBox = _CredentialBox(
      stackActions: stackActions,
      label: Text(_lan ? '本机局域网 IP' : '本机识别码'),
      trailingLabel: _lan && endpoint != null ? '端口 ${lan!.port}' : null,
      value: localAddress,
      valueStyle: NdTextStyle.identifier.copyWith(fontSize: _lan ? 22 : 26),
      actions: [
        _credentialAction(
          NdGlyph.copy,
          '复制$label',
          endpoint == null ? null : () => _copy(endpoint, label),
        ),
        _credentialAction(
          _localAddressVisible ? NdGlyph.eyeOff : NdGlyph.eye,
          _localAddressVisible ? '隐藏$label' : '显示$label',
          endpoint == null
              ? null
              : () => setState(
                  () => _localAddressVisible = !_localAddressVisible,
                ),
        ),
      ],
    );
    final passwordBox = _CredentialBox(
      stackActions: stackActions,
      label: ConnectionModeMenu(host: host, directory: !_lan),
      valueStyle: securityOnly
          ? NdTextStyle.body
          : NdTextStyle.identifier.copyWith(fontSize: 22),
      value: securityOnly
          ? '仅支持安全密码连接'
          : code == null
          ? '—'
          : (_localPasswordVisible ? code : '••••••'),
      actions: securityOnly
          ? const []
          : [
              _credentialAction(
                NdGlyph.copy,
                '复制临时密码',
                code == null ? null : () => _copy(code, '临时密码'),
              ),
              _credentialAction(
                NdGlyph.refresh,
                '换一个临时密码',
                host == null || code == null || _rotating
                    ? null
                    : () => _rotate(host),
              ),
              _credentialAction(
                _localPasswordVisible ? NdGlyph.eyeOff : NdGlyph.eye,
                _localPasswordVisible ? '隐藏临时密码' : '显示临时密码',
                code == null
                    ? null
                    : () => setState(
                        () => _localPasswordVisible = !_localPasswordVisible,
                      ),
              ),
            ],
    );
    final issue = !enabled && host != null
        ? '本机接收已关闭'
        : _lan
        ? host?.lanIssue ?? host?.issue
        : host?.issue ??
              (host != null && host.directoryOrigin == null
                  ? '尚未配置 ID 服务'
                  : null);
    final ready =
        enabled &&
        endpoint != null &&
        issue == null &&
        (_lan || host?.directoryStatus == 'online');
    return _AssistSection(
      key: const ValueKey('assist-local-card'),
      icon: _lan ? NdGlyph.lan : NdGlyph.desktop,
      title: '允许连接本机',
      actions: [
        NdBadge(
          ready
              ? '可连接'
              : host != null && !enabled
              ? '已关闭'
              : '未就绪',
          tone: ready ? NdBadgeTone.green : NdBadgeTone.neutral,
          dot: true,
        ),
        NdSwitch(
          label: _lan ? '接收局域网连接' : '接收 ID 连接',
          value: enabled,
          onChanged:
              host == null || settings == null || host.loading || host.applying
              ? null
              : (value) => widget.onReceiverChanged(
                  settings.withLanListener(
                    lanAllowed: _lan ? value : null,
                    idReceiveDisabled: _lan ? null : !value,
                  ),
                ),
        ),
      ],
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: NdSpace.xs,
        children: [
          NdCard(
            filled: true,
            child: split
                ? Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    spacing: NdSpace.xxl,
                    children: [
                      Expanded(child: addressBox),
                      Expanded(child: passwordBox),
                    ],
                  )
                : Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    spacing: NdSpace.lg,
                    children: [addressBox, passwordBox],
                  ),
          ),
          Wrap(
            spacing: NdSpace.sm,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              NdButton(
                key: const ValueKey('assist-copy'),
                size: NdButtonSize.sm,
                variant: NdButtonVariant.ghost,
                glyph: NdGlyph.copy,
                onPressed: endpoint == null || !securityOnly && code == null
                    ? null
                    : () => securityOnly
                          ? _copy(endpoint, label)
                          : _copy('$endpoint\n$code', '$label和密码'),
                child: const Text('复制邀请信息'),
              ),
              if (host != null &&
                  (host.directoryOrigin == null && !_lan || _lan))
                NdButton(
                  size: NdButtonSize.sm,
                  variant: NdButtonVariant.ghost,
                  onPressed: widget.onSettings,
                  child: Text(_lan ? '监听网卡与端口' : '配置 ID 服务'),
                ),
            ],
          ),
          if (issue != null)
            Text(issue, style: Theme.of(context).textTheme.bodySmall),
        ],
      ),
    );
  }

  Widget _remote(double width) {
    final inline = width >= 380;
    final target = _targetField(inline);
    final connect = NdButton(
      key: const ValueKey('assist-connect'),
      variant: NdButtonVariant.accent,
      size: NdButtonSize.lg,
      height: 40,
      glyph: NdGlyph.link,
      keepAccentWhenDisabled: true,
      loading: widget.connecting,
      onPressed: _canConnect ? _connect : null,
      child: Text(widget.connecting ? '连接中…' : '连接'),
    );
    final password = NdInput(
      fieldKey: const ValueKey('assist-password'),
      label: '连接密码',
      height: 40,
      hint: '输入临时密码或安全密码',
      controller: _password,
      focusNode: _passwordFocus,
      enabled: !widget.connecting,
      textInputAction: TextInputAction.go,
      obscureText: !_remotePasswordVisible,
      enableSuggestions: false,
      autocorrect: false,
      inputFormatters: [LengthLimitingTextInputFormatter(24)],
      onChanged: (_) => setState(() {}),
      onSubmitted: (_) => _connect(),
      suffix: _credentialAction(
        _remotePasswordVisible ? NdGlyph.eyeOff : NdGlyph.eye,
        _remotePasswordVisible ? '隐藏对方密码' : '显示对方密码',
        () => setState(() => _remotePasswordVisible = !_remotePasswordVisible),
      ),
    );
    final remember = NdCheckbox(
      key: const ValueKey('assist-remember'),
      label: '记住密码',
      value: widget.rememberPasswords && _rememberPassword,
      onChanged: !widget.rememberPasswords || widget.connecting
          ? null
          : (value) => setState(() => _rememberPassword = value),
    );
    return _AssistSection(
      key: const ValueKey('assist-remote-card'),
      icon: NdGlyph.link,
      title: '控制其他电脑',
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: NdSpace.md,
        children: [
          if (inline)
            Row(
              crossAxisAlignment: CrossAxisAlignment.end,
              spacing: NdSpace.sm,
              children: [
                Expanded(child: target),
                SizedBox(width: 100, child: connect),
              ],
            )
          else ...[
            target,
            connect,
          ],
          if (inline)
            Row(
              crossAxisAlignment: CrossAxisAlignment.end,
              spacing: NdSpace.md,
              children: [
                Expanded(child: password),
                Padding(
                  padding: const EdgeInsets.only(bottom: NdSpace.xs),
                  child: SizedBox(width: 120, child: remember),
                ),
              ],
            )
          else ...[
            password,
            Align(alignment: AlignmentDirectional.centerStart, child: remember),
          ],
          if (isTemporaryPassword(_password.text))
            SecurityPasswordChoice(
              value: _remoteSecurity,
              onChanged: widget.connecting
                  ? null
                  : (value) => setState(() => _remoteSecurity = value),
            ),
        ],
      ),
    );
  }

  Widget _targetField(bool inline) => _lan
      ? _AssistField(
          label: '对方局域网 IP 与端口',
          child: Row(
            spacing: NdSpace.sm,
            children: [
              Expanded(
                child: NdInput(
                  fieldKey: const ValueKey('assist-ip'),
                  height: 40,
                  controller: _address,
                  focusNode: _targetFocus,
                  inputFormatters: [LengthLimitingTextInputFormatter(100)],
                  enabled: !widget.connecting,
                  textInputAction: TextInputAction.next,
                  hint: '例如 192.168.1.108 或 [fd00::1]',
                  suffix: _targetAction(_address),
                  onChanged: (_) => setState(() {}),
                  onSubmitted: (_) => _passwordFocus.requestFocus(),
                ),
              ),
              SizedBox(
                width: inline ? 92 : 72,
                child: NdInput(
                  fieldKey: const ValueKey('assist-port'),
                  height: 40,
                  controller: _port,
                  enabled: !widget.connecting,
                  textInputAction: TextInputAction.next,
                  inputFormatters: [
                    FilteringTextInputFormatter.digitsOnly,
                    LengthLimitingTextInputFormatter(5),
                  ],
                  hint: '端口',
                  onChanged: (_) => setState(() {}),
                  onSubmitted: (_) => _passwordFocus.requestFocus(),
                ),
              ),
            ],
          ),
        )
      : NdInput(
          fieldKey: const ValueKey('assist-id'),
          height: 40,
          label: '对方的识别码',
          hint: '9 位数字（例如 731 048 295）',
          suffix: _targetAction(_id),
          controller: _id,
          focusNode: _targetFocus,
          enabled: !widget.connecting,
          textInputAction: TextInputAction.next,
          inputFormatters: [
            FilteringTextInputFormatter.allow(RegExp(r'[0-9 ]')),
            LengthLimitingTextInputFormatter(11),
          ],
          onChanged: (_) => setState(() {}),
          onSubmitted: (_) => _passwordFocus.requestFocus(),
        );
}

String _displayAddress(String address, bool visible) {
  if (visible) return address;
  final ipv4 = address.split('.');
  if (ipv4.length == 4) return '${ipv4.first}.***.***.${ipv4.last}';
  final groups = address.split(':').where((part) => part.isNotEmpty).toList();
  return groups.length < 2 ? '[***]' : '[${groups.first}:***:${groups.last}]';
}

Widget _credentialAction(NdGlyph icon, String label, VoidCallback? activate) =>
    NdIconButton(
      glyph: icon,
      tooltip: label,
      size: NdButtonSize.sm,
      onPressed: activate,
    );
