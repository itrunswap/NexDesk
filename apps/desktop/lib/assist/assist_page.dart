import 'dart:io' show InternetAddress;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../connection/desktop_settings.dart';
import '../connection/password_policy.dart';
import '../connection/target_validator.dart';
import '../lan/connection_password.dart';
import '../lan/host_controller.dart';
import '../ui/nexdesk_theme.dart';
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
  });

  final TargetValidator? validator;
  final HostController? host;
  final bool connecting, active;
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

  void _notice(String message) =>
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(message)));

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
    field.text.isEmpty ? Icons.content_paste_outlined : Icons.close,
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
  Widget build(BuildContext context) => WorkspacePage(
    title: '远程协助',
    subtitle: _lan
        ? '使用局域网 IP、端口和连接密码直连同一网络中的电脑'
        : '用设备识别码和连接密码，快速控制不在同一局域网的电脑',
    actions: _AssistModes(selected: _mode, onSelect: _select),
    child: LayoutBuilder(
      builder: (context, constraints) {
        final pair = constraints.maxWidth >= 460;
        final wide = constraints.maxWidth >= 916;
        final minimum = wide ? 348.0 : 396.0;
        final cardWidth = pair
            ? (constraints.maxWidth - 20) / 2
            : constraints.maxWidth;
        final local = _local(minimum, wide, cardWidth);
        final remote = _remote(minimum, cardWidth);
        return pair
            ? IntrinsicHeight(
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Expanded(child: local),
                    const SizedBox(width: 20),
                    Expanded(child: remote),
                  ],
                ),
              )
            : Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [local, const SizedBox(height: 20), remote],
              );
      },
    ),
  );

  Widget _local(double minimum, bool wide, double cardWidth) {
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
        : _displayId(endpoint, _localAddressVisible);
    final addressBox = _CredentialBox(
      stackActions: (wide ? (cardWidth - 56) / 2 : cardWidth - 44) < 210,
      label: Text(_lan ? '本机局域网 IP' : '本机识别码'),
      trailingLabel: _lan && endpoint != null ? '端口 ${lan!.port}' : null,
      value: localAddress,
      actions: [
        _credentialAction(
          Icons.content_copy_outlined,
          '复制$label',
          endpoint == null ? null : () => _copy(endpoint, label),
        ),
        _credentialAction(
          _localAddressVisible
              ? Icons.visibility_off_outlined
              : Icons.visibility_outlined,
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
      stackActions: (wide ? (cardWidth - 56) / 2 : cardWidth - 44) < 206,
      label: ConnectionModeMenu(host: host, directory: !_lan),
      value: securityOnly
          ? '仅支持安全密码连接'
          : code == null
          ? '—'
          : (_localPasswordVisible ? code : '••••••'),
      actions: securityOnly
          ? const []
          : [
              _credentialAction(
                Icons.content_copy_outlined,
                '复制临时密码',
                code == null ? null : () => _copy(code, '临时密码'),
              ),
              _credentialAction(
                Icons.refresh,
                '换一个临时密码',
                host == null || code == null || _rotating
                    ? null
                    : () => _rotate(host),
              ),
              _credentialAction(
                _localPasswordVisible
                    ? Icons.visibility_off_outlined
                    : Icons.visibility_outlined,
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
    return _AssistCard(
      key: const ValueKey('assist-local-card'),
      minimum: minimum,
      icon: _lan ? Icons.lan_outlined : Icons.desktop_windows_outlined,
      title: _lan ? '别人用局域网 IP 连我' : '别人用识别码连我',
      subtitle: _lan ? '将本机局域网地址、端口和连接密码发给对方' : '将本机识别码和连接密码发给对方，建立端到端加密连接',
      trailing: WarmSwitch(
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
      action: FilledButton.icon(
        key: const ValueKey('assist-copy'),
        style: _cta,
        onPressed: endpoint == null || !securityOnly && code == null
            ? null
            : () => securityOnly
                  ? _copy(endpoint, label)
                  : _copy('$endpoint\n$code', '$label和密码'),
        icon: const Icon(Icons.content_copy_outlined, size: 17),
        label: Text(
          securityOnly ? '复制$label' : '复制$label和密码',
          textAlign: TextAlign.center,
        ),
      ),
      body: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (wide)
            IntrinsicHeight(
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Expanded(child: addressBox),
                  const SizedBox(width: 12),
                  Expanded(child: passwordBox),
                ],
              ),
            )
          else ...[
            addressBox,
            const SizedBox(height: 12),
            passwordBox,
          ],
          if (issue != null)
            Padding(
              padding: const EdgeInsets.only(top: 10),
              child: Text(issue, style: Theme.of(context).textTheme.bodySmall),
            ),
          if (host != null && (host.directoryOrigin == null && !_lan || _lan))
            Align(
              alignment: Alignment.centerLeft,
              child: TextButton(
                onPressed: widget.onSettings,
                child: Text(_lan ? '监听网卡与端口' : '配置 ID 服务'),
              ),
            ),
        ],
      ),
    );
  }

  Widget _remote(double minimum, double cardWidth) => _AssistCard(
    key: const ValueKey('assist-remote-card'),
    minimum: minimum,
    icon: Icons.link,
    title: '控制别人的电脑',
    subtitle: _lan ? '输入对方的局域网地址、端口和连接密码' : '输入对方「远程协助」里的识别码和连接密码',
    body: Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (_lan)
          _AssistField(
            label: '对方局域网 IP 与端口',
            child: Row(
              children: [
                Expanded(
                  child: TextField(
                    key: const ValueKey('assist-ip'),
                    controller: _address,
                    focusNode: _targetFocus,
                    maxLength: 100,
                    enabled: !widget.connecting,
                    textInputAction: TextInputAction.next,
                    onChanged: (_) => setState(() {}),
                    onSubmitted: (_) => _passwordFocus.requestFocus(),
                    decoration: InputDecoration(
                      hintText: '例如 192.168.1.108 或 [fd00::1]',
                      counterText: '',
                      suffixIcon: _targetAction(_address),
                      suffixIconConstraints: const BoxConstraints.tightFor(
                        width: 30,
                      ),
                    ),
                  ),
                ),
                const SizedBox(width: 10),
                SizedBox(
                  width: cardWidth >= 345 ? 108 : 86,
                  child: TextField(
                    key: const ValueKey('assist-port'),
                    controller: _port,
                    maxLength: 5,
                    enabled: !widget.connecting,
                    textInputAction: TextInputAction.next,
                    inputFormatters: [FilteringTextInputFormatter.digitsOnly],
                    onChanged: (_) => setState(() {}),
                    onSubmitted: (_) => _passwordFocus.requestFocus(),
                    decoration: const InputDecoration(
                      hintText: '端口',
                      counterText: '',
                    ),
                  ),
                ),
              ],
            ),
          )
        else
          _AssistField(
            label: '对方的识别码',
            child: TextField(
              key: const ValueKey('assist-id'),
              controller: _id,
              focusNode: _targetFocus,
              maxLength: 11,
              enabled: !widget.connecting,
              textInputAction: TextInputAction.next,
              inputFormatters: [
                FilteringTextInputFormatter.allow(RegExp(r'[0-9 ]')),
              ],
              onChanged: (_) => setState(() {}),
              onSubmitted: (_) => _passwordFocus.requestFocus(),
              decoration: InputDecoration(
                hintText: '9 位数字（例如 731048295）',
                counterText: '',
                suffixIcon: _targetAction(_id),
                suffixIconConstraints: const BoxConstraints.tightFor(width: 34),
              ),
            ),
          ),
        const SizedBox(height: 16),
        _AssistField(
          label: '连接密码',
          child: TextField(
            key: const ValueKey('assist-password'),
            controller: _password,
            focusNode: _passwordFocus,
            enabled: !widget.connecting,
            textInputAction: TextInputAction.go,
            obscureText: !_remotePasswordVisible,
            enableSuggestions: false,
            autocorrect: false,
            maxLength: 24,
            onChanged: (_) => setState(() {}),
            onSubmitted: (_) => _connect(),
            decoration: InputDecoration(
              hintText: '输入临时密码或安全密码',
              counterText: '',
              suffixIcon: _credentialAction(
                _remotePasswordVisible
                    ? Icons.visibility_off_outlined
                    : Icons.visibility_outlined,
                _remotePasswordVisible ? '隐藏对方密码' : '显示对方密码',
                () => setState(
                  () => _remotePasswordVisible = !_remotePasswordVisible,
                ),
              ),
            ),
          ),
        ),
        if (isTemporaryPassword(_password.text))
          SecurityPasswordChoice(
            value: _remoteSecurity,
            onChanged: widget.connecting
                ? null
                : (value) => setState(() => _remoteSecurity = value),
          ),
      ],
    ),
    action: FilledButton.icon(
      key: const ValueKey('assist-connect'),
      style: _cta,
      onPressed: _canConnect ? _connect : null,
      icon: const Icon(Icons.link, size: 18),
      label: Text(widget.connecting ? '连接中…' : '连接'),
    ),
  );

  static final _cta = FilledButton.styleFrom(
    minimumSize: const Size.fromHeight(42),
    textStyle: const TextStyle(fontSize: 14, fontWeight: FontWeight.w600),
    tapTargetSize: MaterialTapTargetSize.shrinkWrap,
    shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10)),
  );
}

String _displayId(String id, bool visible) => id.length == 9
    ? '${id.substring(0, 3)} ${visible ? id.substring(3, 6) : '***'} ${id.substring(6)}'
    : '—';

String _displayAddress(String address, bool visible) {
  if (visible) return address;
  final ipv4 = address.split('.');
  if (ipv4.length == 4) return '${ipv4.first}.***.***.${ipv4.last}';
  final groups = address.split(':').where((part) => part.isNotEmpty).toList();
  return groups.length < 2 ? '[***]' : '[${groups.first}:***:${groups.last}]';
}

Widget _credentialAction(IconData icon, String label, VoidCallback? activate) =>
    IconButton(
      icon: Icon(icon, size: 16),
      tooltip: label,
      onPressed: activate,
      iconSize: 16,
      style: IconButton.styleFrom(
        fixedSize: const Size.square(28),
        minimumSize: const Size.square(28),
        tapTargetSize: MaterialTapTargetSize.shrinkWrap,
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(7)),
      ),
      visualDensity: VisualDensity.compact,
      padding: EdgeInsets.zero,
    );
