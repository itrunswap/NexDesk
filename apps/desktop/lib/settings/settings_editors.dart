part of 'settings_page.dart';

class _RecordShortcut extends StatefulWidget {
  const _RecordShortcut({required this.action, required this.unavailable});
  final SessionShortcut action;
  final List<SessionHotkey> unavailable;

  @override
  State<_RecordShortcut> createState() => _RecordShortcutState();
}

class _RecordShortcutState extends State<_RecordShortcut> {
  String? _issue;

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: Text(widget.action.label),
    content: Focus(
      autofocus: true,
      onKeyEvent: (_, event) {
        if (event is! KeyDownEvent ||
            event.logicalKey == LogicalKeyboardKey.escape) {
          return KeyEventResult.ignored;
        }
        final key = event.logicalKey;
        if (HardwareKeyboard.instance.isLogicalKeyPressed(key) &&
            key.keyLabel.isEmpty) {
          return KeyEventResult.ignored;
        }
        if ({
          LogicalKeyboardKey.controlLeft,
          LogicalKeyboardKey.controlRight,
          LogicalKeyboardKey.altLeft,
          LogicalKeyboardKey.altRight,
          LogicalKeyboardKey.shiftLeft,
          LogicalKeyboardKey.shiftRight,
          LogicalKeyboardKey.metaLeft,
          LogicalKeyboardKey.metaRight,
        }.contains(key)) {
          return KeyEventResult.ignored;
        }
        final mods = SessionHotkey.activeModifiers();
        if (mods == 0 ||
            widget.unavailable.any(
              (item) => item.key == key.keyId && item.modifiers == mods,
            )) {
          setState(() => _issue = mods == 0 ? '请按住至少一个修饰键。' : '该组合键已用于其他操作。');
        } else {
          Navigator.pop(context, SessionHotkey(key.keyId, mods));
        }
        return KeyEventResult.handled;
      },
      child: SizedBox(width: 330, child: Text(_issue ?? '请按下新的组合键。')),
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.pop(context),
        child: const Text('取消'),
      ),
    ],
  );
}

class _ProxySettings extends StatefulWidget {
  const _ProxySettings({
    super.key,
    required this.initial,
    required this.saving,
    required this.onSave,
    required this.onTest,
  });
  final Map<String, Object?> initial;
  final bool saving;
  final Future<bool> Function(Map<String, Object?>, String?) onSave;
  final Future<String?> Function()? onTest;

  @override
  State<_ProxySettings> createState() => _ProxySettingsState();
}

class _ProxySettingsState extends State<_ProxySettings> {
  late final _host = TextEditingController(
    text: widget.initial['host'] as String? ?? '',
  );
  late final _port = TextEditingController(
    text: widget.initial['port']?.toString() ?? '',
  );
  late final _username = TextEditingController(
    text: widget.initial['username'] as String? ?? '',
  );
  final _password = TextEditingController();
  late bool _enabled = widget.initial['enabled'] == true;
  late bool _socks = widget.initial['socks5'] == true;
  String? _issue;
  bool _clearPassword = false;
  bool _testing = false;
  String? _testResult;

  @override
  void dispose() {
    _host.dispose();
    _port.dispose();
    _username.dispose();
    _password.dispose();
    super.dispose();
  }

  Future<void> _save() async {
    final port = int.tryParse(_port.text);
    if (_password.text.isNotEmpty && _username.text.trim().isEmpty) {
      setState(() => _issue = '请填写代理认证用户名。');
      return;
    }
    if (_enabled &&
        (_host.text.trim().isEmpty ||
            port == null ||
            port < 1 ||
            port > 65535)) {
      setState(() => _issue = '请填写有效的代理地址与端口。');
      return;
    }
    final messenger = ScaffoldMessenger.of(context);
    final clearing = _clearPassword;
    final saved = await widget.onSave({
      'enabled': _enabled,
      'socks5': _socks,
      'host': _host.text.trim(),
      'port': port,
      'username': _username.text.trim(),
    }, clearing ? '' : (_password.text.isEmpty ? null : _password.text));
    if (saved && messenger.mounted) {
      messenger.showSnackBar(
        SnackBar(content: Text(clearing ? '代理配置已保存，已清除该账号的代理密码。' : '代理配置已保存。')),
      );
    }
    if (!mounted) return;
    setState(() {
      _issue = saved ? null : '无法保存代理设置或访问系统凭据库。';
      _testResult = null;
      if (saved) _clearPassword = false;
    });
    if (saved) _password.clear();
  }

  Future<void> _test() async {
    if (widget.onTest == null || _testing) return;
    setState(() => _testing = true);
    final issue = await widget.onTest!();
    if (!mounted) return;
    setState(() {
      _testing = false;
      _testResult = issue ?? '使用已保存的配置连接 ID 服务成功。';
    });
  }

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      _SettingRow(
        title: '开启网络代理',
        description: '用于 ID 服务的目录查询和信令。局域网直连和媒体沿用各自的连接。',
        control: WarmSwitch(
          value: _enabled,
          label: '开启网络代理',
          onChanged: widget.saving
              ? null
              : (value) => setState(() => _enabled = value),
        ),
      ),
      const Divider(height: 1),
      const SizedBox(height: 14),
      _SettingRow(
        title: '代理协议',
        description: '按你的代理服务器配置选择协议。',
        control: _PreferenceSelect<bool>(
          value: _socks,
          options: const {false: 'HTTP', true: 'SOCKS5'},
          onChanged: widget.saving || !_enabled
              ? null
              : (value) => setState(() => _socks = value == true),
        ),
      ),
      LayoutBuilder(
        builder: (context, size) {
          final width = size.maxWidth >= 390
              ? (size.maxWidth - 12) / 2
              : size.maxWidth;
          return Wrap(
            spacing: 12,
            runSpacing: 12,
            children: [
              for (final field in [
                _field(_host, '代理 IP / 主机', '例如 proxy.example.test', 253),
                _field(_port, '端口', '例如 7890', 5, digits: true),
                _field(_username, '用户名（可选）', '代理认证用户名', 128),
                _field(_password, '密码（可选）', '留空保留已保存的密码', 128, secret: true),
              ])
                SizedBox(width: width, child: field),
            ],
          );
        },
      ),
      CheckboxListTile(
        dense: true,
        contentPadding: EdgeInsets.zero,
        controlAffinity: ListTileControlAffinity.leading,
        value: _clearPassword,
        onChanged:
            widget.saving ||
                (!_enabled && (_host.text.isEmpty || _port.text.isEmpty))
            ? null
            : (value) => setState(() {
                _clearPassword = value == true;
                if (_clearPassword) _password.clear();
              }),
        title: const Text('清除该账号保存的代理密码'),
      ),
      if (_issue case final text?)
        Padding(padding: const EdgeInsets.only(top: 12), child: Text(text)),
      if (_testResult case final result?) Text(result),
      Padding(
        padding: const EdgeInsets.symmetric(vertical: 12),
        child: Align(
          alignment: Alignment.centerRight,
          child: Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              OutlinedButton(
                onPressed: widget.onTest == null || widget.saving || _testing
                    ? null
                    : _test,
                child: Text(_testing ? '正在测试…' : '测试已保存配置'),
              ),
              FilledButton(
                onPressed: widget.saving || _testing ? null : _save,
                child: const Text('保存代理配置'),
              ),
            ],
          ),
        ),
      ),
    ],
  );

  Widget _field(
    TextEditingController controller,
    String label,
    String hint,
    int limit, {
    bool digits = false,
    bool secret = false,
  }) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    children: [
      Text(label, style: Theme.of(context).textTheme.labelMedium),
      const SizedBox(height: 7),
      TextField(
        controller: controller,
        enabled: !widget.saving && _enabled && (!secret || !_clearPassword),
        obscureText: secret,
        autocorrect: !secret,
        enableSuggestions: !secret,
        maxLength: limit,
        inputFormatters: digits
            ? [FilteringTextInputFormatter.digitsOnly]
            : null,
        decoration: InputDecoration(hintText: hint, counterText: ''),
      ),
    ],
  );
}
