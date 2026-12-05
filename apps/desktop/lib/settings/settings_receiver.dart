part of 'settings_page.dart';

class _ConnectionSettings extends StatefulWidget {
  const _ConnectionSettings({
    super.key,
    required this.host,
    required this.enabled,
    required this.suggestedDirectory,
    required this.onSave,
  });

  final HostController host;
  final bool enabled;
  final String? suggestedDirectory;
  final Future<void> Function(DesktopSettings) onSave;

  @override
  State<_ConnectionSettings> createState() => _ConnectionSettingsState();
}

class _ConnectionSettingsState extends State<_ConnectionSettings> {
  late final _initial = widget.host.settingsDraft;
  late final _default = normalizeDirectoryOrigin(widget.host.defaultDirectory);
  late final _suggested = normalizeDirectoryOrigin(
    widget.suggestedDirectory ?? '',
  );
  late bool _custom = _suggested == null
      ? _initial.useSelfHosted
      : _suggested != _default;
  late String _directory = _suggested != null && _suggested != _default
      ? _suggested
      : _initial.directory;
  late String _address = _initial.address;
  late bool _allowed = _initial.lanAllowed, _relay = _initial.forceRelay;
  late final _port = TextEditingController(text: _initial.port.toString());
  bool _working = false, _testing = false;
  String? _issue, _testStatus;

  bool get _enabled => widget.enabled && !_working;
  String? get _origin =>
      _custom ? normalizeDirectoryOrigin(_directory) : _default;

  @override
  void dispose() {
    _port.dispose();
    super.dispose();
  }

  Future<void> _editDirectory({bool enable = false}) async {
    final value = await NdModal.show<String>(
      context,
      builder: (_) => _SelfHostedDialog(origin: _directory),
    );
    if (!mounted || value == null) return;
    setState(() {
      _directory = value;
      _custom = _custom || enable;
      _testStatus = null;
      _issue = null;
    });
  }

  Future<void> _test() async {
    final origin = _origin;
    if (origin == null) return;
    setState(() {
      _testing = true;
      _testStatus = null;
    });
    final issue = await widget.host.checkDirectory(origin);
    if (!mounted) return;
    setState(() {
      _testing = false;
      _testStatus = origin == _origin
          ? issue ?? '邻窗 Twinsill 目录可达，协议版本兼容。'
          : null;
    });
  }

  Future<void> _save() async {
    final port = int.tryParse(_port.text);
    final validPort = port != null && port >= 1 && port <= 65535;
    final origin = normalizeDirectoryOrigin(_directory);
    if (_allowed && !validPort || _custom && origin == null) {
      setState(() {
        _issue = _allowed && !validPort
            ? '本机监听端口须为 1–65535。'
            : '请填写有效的自托管服务地址。';
      });
      return;
    }
    setState(() {
      _working = true;
      _issue = null;
    });
    try {
      final config = widget.host.settingsDraft;
      await widget.onSave(
        config.withLanListener(
          useSelfHosted: _custom,
          directory: origin ?? '',
          forceRelay: _relay,
          lanAllowed: _allowed,
          address: _address,
          port: validPort ? port : config.port,
        ),
      );
    } finally {
      if (mounted) setState(() => _working = false);
    }
  }

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      _SettingRow(
        title: '使用自托管服务',
        description: _origin ?? '尚未配置 ID 服务。',
        control: NdSwitch(
          label: '使用自托管服务',
          value: _custom,
          onChanged: !_enabled
              ? null
              : (value) {
                  if (value && normalizeDirectoryOrigin(_directory) == null) {
                    _editDirectory(enable: true);
                  } else {
                    setState(() {
                      _custom = value;
                      _testStatus = null;
                    });
                  }
                },
        ),
      ),
      Wrap(
        spacing: 8,
        runSpacing: 8,
        children: [
          NdButton(
            onPressed: _enabled ? _editDirectory : null,
            child: const Text('编辑自托管地址'),
          ),
          NdButton(
            onPressed: _enabled && !_testing && _origin != null ? _test : null,
            child: Text(_testing ? '正在测试…' : '测试连接'),
          ),
        ],
      ),
      if (_testStatus case final status?)
        Padding(
          padding: const EdgeInsets.only(top: 8),
          child: Semantics(liveRegion: true, child: Text(status)),
        ),
      _SettingRow(
        title: '仅通过 TURN 中继',
        description: '用于本机发起的新 ID 会话。',
        control: NdSwitch(
          value: _relay,
          label: '仅通过 TURN 中继',
          onChanged: _enabled
              ? (value) => setState(() => _relay = value)
              : null,
        ),
      ),
      _SettingRow(
        title: '允许局域网设备连接本机',
        description: '通过局域网监听网卡接受连接。',
        control: NdSwitch(
          value: _allowed,
          label: '允许局域网设备连接本机',
          onChanged: _enabled
              ? (value) => setState(() => _allowed = value)
              : null,
        ),
      ),
      _SettingRow(
        title: '监听网卡',
        description: '自动模式选择一个可用的私网地址。',
        control: NdSelect<String>(
          width: 216,
          value: _address,
          options: {
            '': '自动选择私网地址',
            for (final address in widget.host.interfaces) address: address,
            if (_address.isNotEmpty &&
                !widget.host.interfaces.contains(_address))
              _address: '$_address（当前不可用）',
          },
          onChanged: !_enabled || !_allowed
              ? null
              : (value) {
                  if (value != null) setState(() => _address = value);
                },
        ),
      ),
      _PortField(
        controller: _port,
        label: '本机监听端口',
        enabled: _enabled && _allowed,
      ),
      if (_issue case final issue?)
        Padding(
          padding: const EdgeInsets.only(top: 8),
          child: Text(issue, style: TextStyle(color: context.nd.dangerText)),
        ),
      const SizedBox(height: 12),
      Wrap(
        spacing: 8,
        runSpacing: 8,
        children: [
          NdButton(
            onPressed: _enabled ? widget.host.refreshDevices : null,
            child: const Text('刷新网卡和显示器'),
          ),
          NdButton(
            variant: NdButtonVariant.primary,
            onPressed: _enabled ? _save : null,
            child: const Text('保存连接服务'),
          ),
        ],
      ),
    ],
  );
}

class _FolderSetting extends StatefulWidget {
  const _FolderSetting({
    super.key,
    required this.initial,
    required this.label,
    required this.enabled,
    required this.onSave,
  });

  final String initial, label;
  final bool enabled;
  final Future<void> Function(String) onSave;

  @override
  State<_FolderSetting> createState() => _FolderSettingState();
}

class _FolderSettingState extends State<_FolderSetting> {
  late final _path = TextEditingController(text: widget.initial);

  @override
  void dispose() {
    _path.dispose();
    super.dispose();
  }

  Future<void> _browse() async {
    try {
      final value = await NativePreview.selectDirectory();
      if (mounted && value != null) _path.text = value;
    } on PlatformException {
      _directoryIssue();
    } on MissingPluginException {
      _directoryIssue();
    }
  }

  void _directoryIssue() {
    if (mounted) {
      NdToastOverlay.show(
        context,
        '无法选择目录，请手动填写完整路径。',
        tone: NdBadgeTone.danger,
      );
    }
  }

  @override
  Widget build(BuildContext context) => FocusTraversalGroup(
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      spacing: 8,
      children: [
        NdInput(
          controller: _path,
          enabled: widget.enabled,
          label: widget.label,
        ),
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            NdButton(
              onPressed: widget.enabled ? _browse : null,
              child: const Text('选择目录'),
            ),
            NdButton(
              variant: NdButtonVariant.ghost,
              onPressed: widget.enabled
                  ? () => widget.onSave(_path.text.trim())
                  : null,
              child: const Text('保存目录'),
            ),
          ],
        ),
      ],
    ),
  );
}

Future<bool> applyReceiverSettings(
  BuildContext context,
  HostController host,
  DesktopSettings settings,
) async {
  var afterSession = false;
  if (host.affectsCurrentSession(settings)) {
    final choice = await NdModal.show<bool>(
      context,
      builder: (context) => NdModal(
        title: '应用接收设置',
        actions: [
          NdButton(
            variant: NdButtonVariant.ghost,
            onPressed: () => Navigator.pop(context),
            child: const Text('取消'),
          ),
          NdButton(
            variant: NdButtonVariant.ghost,
            onPressed: () => Navigator.pop(context, true),
            child: const Text('会话结束后应用'),
          ),
          NdButton(
            variant: NdButtonVariant.primary,
            onPressed: () => Navigator.pop(context, false),
            child: const Text('立即应用'),
          ),
        ],
        child: const Text('立即应用将断开受影响的来访会话。也可以等待会话结束。'),
      ),
    );
    if (!context.mounted || choice == null) return false;
    afterSession = choice;
  }
  final issue = await host.saveSettings(settings, afterSession: afterSession);
  if (context.mounted && (issue != null || afterSession)) {
    NdToastOverlay.show(
      context,
      issue ?? '会话结束后应用设置。',
      tone: issue == null ? NdBadgeTone.neutral : NdBadgeTone.danger,
    );
  }
  return issue == null;
}

class _SelfHostedDialog extends StatefulWidget {
  const _SelfHostedDialog({required this.origin});

  final String origin;

  @override
  State<_SelfHostedDialog> createState() => _SelfHostedDialogState();
}

class _SelfHostedDialogState extends State<_SelfHostedDialog> {
  late final _uri = Uri.tryParse(widget.origin);
  late final _server = TextEditingController(text: _editableAddress(_uri));
  late final _port = TextEditingController(
    text: _uri?.hasPort == true ? _uri!.port.toString() : '',
  );
  String? _error;

  static String _editableAddress(Uri? uri) {
    if (uri == null || uri.host.isEmpty) return '';
    final host = uri.host.contains(':') ? '[${uri.host}]' : uri.host;
    return uri.scheme == 'http' ? 'http://$host' : host;
  }

  void _confirm() {
    final origin = directoryOriginFromFields(_server.text, _port.text);
    if (origin == null) {
      setState(() => _error = '请输入有效的服务器地址和端口。');
      return;
    }
    Navigator.pop(context, origin);
  }

  void _clearError(String _) {
    if (_error != null) setState(() => _error = null);
  }

  @override
  void dispose() {
    _server.dispose();
    _port.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => NdModal(
    title: '自托管 ID 服务',
    width: 392,
    actions: [
      NdButton(
        variant: NdButtonVariant.ghost,
        onPressed: () => Navigator.pop(context),
        child: const Text('取消'),
      ),
      NdButton(
        variant: NdButtonVariant.primary,
        onPressed: _confirm,
        child: const Text('确认'),
      ),
    ],
    child: SizedBox(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        mainAxisSize: MainAxisSize.min,
        children: [
          NdInput(
            fieldKey: const ValueKey('directory-server'),
            controller: _server,
            autofocus: true,
            autocorrect: false,
            textInputAction: TextInputAction.next,
            keyboardType: TextInputType.url,
            label: '服务器地址',
            hint: 'desk.example.test',
            mono: true,
            onChanged: _clearError,
          ),
          const SizedBox(height: NdSpace.md),
          _PortField(
            controller: _port,
            label: '信令 HTTPS 端口',
            hint: '443',
            onChanged: _clearError,
            onSubmitted: (_) => _confirm(),
          ),
          if (_error case final error?) ...[
            const SizedBox(height: 8),
            Semantics(
              liveRegion: true,
              child: Text(
                error,
                style: TextStyle(color: context.nd.dangerText),
              ),
            ),
          ],
        ],
      ),
    ),
  );
}

class _PortField extends StatelessWidget {
  const _PortField({
    required this.controller,
    required this.label,
    this.hint,
    this.enabled = true,
    this.onChanged,
    this.onSubmitted,
  });

  final TextEditingController controller;
  final String label;
  final String? hint;
  final bool enabled;
  final ValueChanged<String>? onChanged, onSubmitted;

  @override
  Widget build(BuildContext context) => NdInput(
    controller: controller,
    enabled: enabled,
    keyboardType: TextInputType.number,
    inputFormatters: [
      FilteringTextInputFormatter.digitsOnly,
      LengthLimitingTextInputFormatter(5),
    ],
    onChanged: onChanged,
    onSubmitted: onSubmitted,
    label: label,
    hint: hint,
    mono: true,
  );
}
