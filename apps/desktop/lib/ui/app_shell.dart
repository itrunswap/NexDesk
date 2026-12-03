import 'dart:async';

import 'package:flutter/material.dart';

import '../assist/assist_page.dart';
import '../assist/temporary_password_dialog.dart';
import '../connection/desktop_settings.dart';
import '../connection/desktop_version.dart';
import '../connection/directory_origin.dart';
import '../connection/session_permissions.dart';
import '../connection/settings_dialog.dart';
import '../connection/target_validator.dart';
import '../devices/device_history.dart';
import '../devices/devices_page.dart';
import '../devices/lan_discovery.dart';
import '../lan/connect_dialog.dart';
import '../lan/connection_approval_dialog.dart';
import '../lan/connection_password.dart';
import '../lan/host_controller.dart';
import '../lan/native_collaboration.dart';
import '../lan/native_desktop.dart';
import '../lan/session_window.dart';
import '../session/session_display_controller.dart';
import '../settings/feedback_page.dart';
import '../settings/settings_page.dart';
import '../settings/workspace_preferences.dart';
import '../transfer/bulk_transfer_queue.dart';
import '../transfer/transfer_page.dart';
import '../wall/quick_connect_dialog.dart';
import '../wall/wall_controller.dart';
import '../wall/wall_page.dart';
import '../wall/wall_session.dart';
import 'workspace_sidebar.dart';

class AppShell extends StatefulWidget {
  const AppShell({
    super.key,
    required this.validator,
    this.desktop,
    this.defaultDirectory = defaultDirectoryOrigin,
  });

  final TargetValidator? validator;
  final NativeDesktop? desktop;
  final String defaultDirectory;

  @override
  State<AppShell> createState() => _AppShellState();
}

class _AppShellState extends State<AppShell> {
  late final _version = loadDesktopVersion();
  WorkspaceDestination _page = WorkspaceDestination.assist;
  SettingsCategory _settingsCategory = SettingsCategory.display;
  WorkspacePreferences _preferences = const WorkspacePreferences();
  HostController? _host;
  DialogRoute<void>? _consentDialog;
  int? _consentId;
  late final _history = DeviceHistory(widget.desktop);
  late final _discovery = LanDiscovery(
    widget.desktop == null
        ? null
        : () => widget.desktop!.local({'operation': 'discover_lan'}),
  );
  late final _wall = WallController(widget.desktop, onEnded: _sessionEnded);
  late final _transfers = BulkTransferQueue(widget.desktop?.collaboration);
  int? _transferViewer;
  bool _prompting = false, _saving = false;
  bool _loadingPreferences = true;

  @override
  void initState() {
    super.initState();
    _history.addListener(_historyChanged);
    _discovery.addListener(_historyChanged);
    _wall.addListener(_historyChanged);
    if (widget.desktop case final desktop?) {
      SessionWindow.onClosed(
        _wall.windowClosed,
        displayPreferences: _sessionDisplayPreferences,
      );
      final host = HostController(
        desktop,
        defaultDirectory: widget.defaultDirectory,
      );
      _host = host;
      host.addListener(_hostChanged);
      unawaited(host.initialize());
      unawaited(_history.load());
      unawaited(_loadPreferences(desktop));
    } else {
      _loadingPreferences = false;
    }
  }

  @override
  void dispose() {
    _history.dispose();
    _discovery.dispose();
    _transfers.dispose();
    _wall.dispose();
    if (widget.desktop != null) SessionWindow.onClosed(null);
    _host?.removeListener(_hostChanged);
    _host?.dispose();
    super.dispose();
  }

  void _sessionEnded(String? issue) {
    if (!mounted) return;
    if (issue != null) _notice(issue);
    unawaited(_history.load());
  }

  void _hostChanged() {
    if (!mounted) return;
    setState(() {});
    _updateDiscovery();
    final host = _host;
    final request = host?.request;
    final current = _consentDialog;
    final navigator = Navigator.of(context);
    if (_consentId != request?.id && current != null) {
      _consentDialog = null;
      _consentId = null;
      if (current.isActive) navigator.removeRoute(current);
    }
    if (request == null || host == null || _consentDialog != null) return;
    var decided = false;
    final dialog = DialogRoute<void>(
      context: context,
      barrierDismissible: false,
      builder: (_) => ConnectionApprovalDialog(
        request: request,
        onDecision: (decision, capabilities, remember) {
          decided = true;
          host.decide(
            request.id,
            decision,
            capabilities: capabilities,
            rememberController: remember,
          );
          final route = _consentDialog;
          if (route != null && route.isActive) navigator.removeRoute(route);
        },
      ),
    );
    _consentDialog = dialog;
    _consentId = request.id;
    unawaited(
      navigator.push(dialog).then((_) {
        if (identical(_consentDialog, dialog)) {
          _consentDialog = null;
          _consentId = null;
        }
        if (!decided && host.request?.id == request.id) {
          host.decide(request.id, 'deny');
        }
      }),
    );
  }

  void _historyChanged() {
    if (mounted) setState(() {});
  }

  Future<bool> _openSettings({String? directory}) async {
    final host = _host;
    if (host == null || host.loading) return false;
    if (host.sources.isEmpty) {
      await host.refreshDevices();
      if (!mounted) return false;
    }
    final saved = await showDialog<bool>(
      context: context,
      barrierDismissible: false,
      builder: (_) => SettingsDialog(host: host, directory: directory),
    );
    return saved == true;
  }

  Future<void> _connect({RecentDevice? recent, AssistTarget? input}) async {
    if (_prompting || (recent == null && input == null)) return;
    setState(() => _prompting = true);
    try {
      await _connectTarget(recent, input);
    } finally {
      if (mounted) setState(() => _prompting = false);
    }
  }

  Future<void> _connectTarget(RecentDevice? recent, AssistTarget? input) async {
    final byIp = input?.lan ?? (recent?.origin == null);
    final host = _host;
    final validator = widget.validator;
    final desktop = widget.desktop;
    if (validator == null || desktop == null) {
      _notice('当前构建未加载远控核心。');
      return;
    }
    if (recent != null && _focusSession(recentTarget(recent))) return;
    if (!mounted) return;
    final oldDirectory = recent?.origin;
    if (oldDirectory != null && oldDirectory != host?.directoryOrigin) {
      final change = await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: const Text('切换连接服务？'),
          content: Text('此设备登记在 $oldDirectory。可在设置中切换至该服务。'),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: const Text('取消'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(context, true),
              child: const Text('打开设置'),
            ),
          ],
        ),
      );
      if (!mounted ||
          change != true ||
          !await _openSettings(directory: oldDirectory)) {
        return;
      }
      if (!mounted || oldDirectory != host?.directoryOrigin) return;
    }
    final address = input?.address ?? recent!.address;
    final portText = input?.port ?? recent!.port.toString();
    final issue = byIp
        ? validator.checkLan(address, portText)
        : validator.checkDeviceId(address);
    if (issue != null) {
      _notice('请核对对方识别码、IP 或端口。');
      return;
    }
    final origin = byIp ? null : host?.directoryOrigin;
    if (!byIp && origin == null) {
      _notice('请先在设置中配置 ID 服务。');
      return;
    }
    final port = byIp ? int.parse(portText) : 0;
    final target = sessionTarget(origin, address, port);
    if (recent == null && _focusSession(target)) return;
    if (_wall.isFull) {
      _notice('已打开 16 路会话，请先断开一项。');
      return;
    }
    if (!mounted) return;
    final label =
        recent?.label ??
        (byIp ? LanTarget(address, portText).endpoint : address);
    final settings = host?.settings ?? const DesktopSettings();
    final permissions = _outgoingPermissions(settings.permissions);
    final collaboration = desktop.collaboration != null;
    final saved =
        _preferences.savePasswords &&
        (recent?.remembered ?? _history.remembered(target));
    final ConnectionPassword? password;
    if (input != null || saved) {
      password = ConnectionPassword.request(
        permissions: permissions,
        offersCollaboration: collaboration,
        code: input?.code ?? '',
        security: input?.security ?? false,
        remember: _preferences.savePasswords,
        stored: input == null && saved,
      );
    } else {
      password = await askConnectionPassword(
        context,
        target: label,
        saved: false,
        offersCollaboration: collaboration,
        permissions: permissions,
        allowRemember: _preferences.savePasswords,
      );
    }
    final credential = password;
    if (!mounted || credential == null) return;
    if (!byIp && origin != host?.directoryOrigin) {
      _notice('ID 服务已切换，请重新选择设备。');
      return;
    }
    final launch = await showDialog<SessionWindowLaunch>(
      context: context,
      barrierDismissible: false,
      builder: (_) => ConnectDialog(
        native: desktop,
        address: address,
        port: port,
        origin: origin,
        label: label,
        password: credential,
        settings: settings,
        preferences: _preferences,
        permissions: permissions,
      ),
    );
    if (launch == null) return;
    if (!mounted) {
      await desktop.preview.stop(launch.viewer);
      return;
    }
    _wall.add(launch);
    _selectPage(WorkspaceDestination.wall, keepFocus: true);
    await _history.load();
  }

  DesktopPermissions _outgoingPermissions(DesktopPermissions settings) {
    final clipboard = _preferences.get<bool>('clipboard');
    if (clipboard == null) return settings;
    final bit = CollaborationCapability.clipboard.bit;
    final capabilities = settings.outgoing.capabilities;
    return DesktopPermissions(
      deviceAuthorization: settings.deviceAuthorization,
      incoming: settings.incoming,
      outgoing: SessionPermissions(
        control: settings.outgoing.control,
        capabilities: clipboard ? capabilities | bit : capabilities & ~bit,
      ),
    );
  }

  bool _focusSession(SessionTarget target) {
    if (!_wall.openTarget(target)) return false;
    _selectPage(WorkspaceDestination.wall, keepFocus: true);
    return true;
  }

  Future<void> _quickConnect() async {
    if (_prompting) return;
    final target = await showDialog<QuickConnectTarget>(
      context: context,
      builder: (_) => QuickConnectDialog(
        devices: _history.devices,
        validator: widget.validator,
        port: widget.validator?.defaultLanPort ?? 53980,
      ),
    );
    if (mounted && target != null) {
      await _connect(input: target.input, recent: target.recent);
    }
  }

  Future<void> _editRecent(RecentDevice device, RecentAction action) async {
    switch (action) {
      case RecentAction.presence:
        await _history.checkPresence(device);
        return;
      case RecentAction.disconnect:
        final target = recentTarget(device);
        for (final session in _wall.sessions) {
          if (session.target == target) {
            await _wall.disconnect(session);
            break;
          }
        }
        return;
      case RecentAction.rename:
      case RecentAction.group:
      case RecentAction.forget:
      case RecentAction.remove:
        break;
    }
    final value = switch (action) {
      RecentAction.rename => await _editLabel('编辑别名', device.label, 64),
      RecentAction.group => await _editLabel(
        '修改分组',
        device.group,
        40,
        hint: '留空可取消分组',
      ),
      _ => null,
    };
    if (!mounted ||
        (action == RecentAction.rename &&
            (value == null || value.trim().isEmpty)) ||
        (action == RecentAction.group && value == null)) {
      return;
    }
    if (action == RecentAction.remove && !await _confirmRemoval(device.label)) {
      return;
    }
    if (!mounted) return;
    try {
      await _history.update(device, action, value: value);
    } on StateError {
      if (mounted) _notice('无法更新系统凭据或近期记录。');
    }
  }

  Future<String?> _editLabel(
    String title,
    String value,
    int limit, {
    String? hint,
  }) => showDialog<String>(
    context: context,
    builder: (context) => AlertDialog(
      title: Text(title),
      content: TextFormField(
        initialValue: value,
        autofocus: true,
        maxLength: limit,
        decoration: InputDecoration(hintText: hint),
        onChanged: (text) => value = text,
        onFieldSubmitted: (text) => Navigator.pop(context, text),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: const Text('取消'),
        ),
        FilledButton(
          onPressed: () => Navigator.pop(context, value),
          child: const Text('保存'),
        ),
      ],
    ),
  );

  Future<bool> _confirmRemoval(String label) async =>
      await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: const Text('移除近期记录？'),
          content: Text('将移除 $label 的记录、已保存密码和设备身份。'),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context, false),
              child: const Text('取消'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(context, true),
              child: const Text('移除'),
            ),
          ],
        ),
      ) ==
      true;

  Future<void> _loadPreferences(NativeDesktop desktop) async {
    try {
      final value = await desktop.local({'operation': 'workspace_preferences'});
      if (mounted) {
        setState(() => _preferences = WorkspacePreferences.fromJson(value));
      }
    } on StateError {
      // An older native library can continue using its existing defaults.
    } finally {
      if (mounted) setState(() => _loadingPreferences = false);
    }
  }

  Future<bool> _savePreferences(
    WorkspacePreferences settings, {
    String? proxyPassword,
    bool reloadProxy = false,
  }) async {
    final native = widget.desktop;
    if (_saving || _loadingPreferences || native == null) return false;
    setState(() => _saving = true);
    try {
      final result = await native.local({
        'operation': 'save_workspace_preferences',
        'settings': settings.toJson(),
        'proxy_password': ?proxyPassword,
      });
      if (mounted) {
        setState(() => _preferences = WorkspacePreferences.fromJson(result));
        if (reloadProxy) {
          _host?.reloadDirectoryProxy();
          unawaited(_history.refresh());
        }
      }
      return true;
    } on StateError {
      if (mounted) _notice('无法保存工作台设置。');
      return false;
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  Future<Map<String, Object?>?> _sessionDisplayPreferences(
    Map<Object?, Object?> change,
  ) async {
    final host = _host;
    if (!mounted || _loadingPreferences || host == null) return null;
    if (change.isNotEmpty) {
      final setting = DisplayPreference.values
          .where((item) => item.key == change['key'])
          .firstOrNull;
      final value = change['value'];
      if (setting == null || !setting.accepts(value)) return null;
      if (setting == DisplayPreference.hardwareEncoder) {
        if (host.loading || host.hasDeferredSettings) return null;
        final config = host.settings.withLanListener(
          softwareEncoding: value == false,
        );
        if (await host.saveSettings(config, afterSession: true) != null) {
          return null;
        }
      } else if (!await _savePreferences(
        _preferences.withValue(setting.key, value),
      )) {
        return null;
      }
    }
    return {
      for (final item in DisplayPreference.values)
        item.key: item.read(_preferences, host.settingsDraft.softwareEncoding),
    };
  }

  Future<void> _clearPresets() async {
    final native = widget.desktop;
    if (native == null) return;
    final confirm = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('还原所有设备的连接预设？'),
        content: const Text('下次连接将使用全局显示和画质设置。'),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('还原'),
          ),
        ],
      ),
    );
    if (!mounted || confirm != true) return;
    try {
      await native.local({'operation': 'clear_session_presets'});
      if (mounted) _notice('已还原设备连接预设。');
    } on StateError {
      if (mounted) _notice('无法还原设备连接预设。');
    }
  }

  Future<void> _changeReceiver(DesktopSettings settings) async {
    final host = _host;
    if (host == null) return;
    var deferred = false;
    if (host.affectsCurrentSession(settings)) {
      final choice = await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: const Text('应用接收设置'),
          content: const Text('立即应用将断开受影响的来访会话。也可以等待会话结束。'),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: const Text('取消'),
            ),
            TextButton(
              onPressed: () => Navigator.pop(context, true),
              child: const Text('会话结束后应用'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(context, false),
              child: const Text('立即应用'),
            ),
          ],
        ),
      );
      if (!mounted || choice == null) return;
      deferred = choice;
    }
    final issue = await host.saveSettings(settings, afterSession: deferred);
    if (!mounted) return;
    if (issue != null) _notice(issue);
    if (issue == null && deferred) _notice('会话结束后应用设置。');
  }

  Future<void> _temporaryPassword() async {
    final host = _host;
    if (host == null) return;
    final result = await askTemporaryPassword(context);
    if (!mounted || result == null) return;
    final issue = await host.changePassword(
      directory: result.$1,
      password: result.$2,
    );
    if (mounted) _notice(issue ?? '临时密码已更新。');
  }

  void _notice(String message) =>
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(message)));

  void _selectPage(WorkspaceDestination page, {bool keepFocus = false}) {
    if (page == _page) {
      if (page == WorkspaceDestination.wall && !keepFocus) _wall.back();
      return;
    }
    FocusManager.instance.primaryFocus?.unfocus();
    if (page != WorkspaceDestination.transfer) _transferViewer = null;
    setState(() => _page = page);
    _wall.show(page == WorkspaceDestination.wall);
    _updateDiscovery();
    if (page == WorkspaceDestination.devices && !_history.hasPresence) {
      unawaited(_history.refresh());
    }
  }

  void _updateDiscovery() => _discovery.configure(
    showing: _page == WorkspaceDestination.devices,
    enabled: _host?.settings.lanDiscoveryDisabled != true,
    network: _host?.interfaces.join(','),
  );

  void _refreshDevices() {
    unawaited(_discovery.refresh());
    unawaited(_history.refresh());
  }

  void _openTransfers(WallSession? session) {
    _transferViewer = session?.viewer;
    _selectPage(WorkspaceDestination.transfer);
  }

  void _settings(SettingsCategory category) {
    setState(() => _settingsCategory = category);
    _selectPage(WorkspaceDestination.settings);
  }

  bool _isOpen(RecentDevice device) => _wall.contains(recentTarget(device));
  String? _devicePresence(RecentDevice device) => _history.presence(device);
  bool get _online =>
      _host?.endpoint != null || _host?.directoryStatus == 'online';
  int get _availableDevices =>
      (_online ? 1 : 0) +
      {
        for (final device in _discovery.devices) device.target,
        for (final device in _history.devices)
          if (_isOpen(device) || _devicePresence(device) == '上次查询在线')
            recentTarget(device),
      }.length;

  String get _status => switch (_host) {
    null => '远控核心不可用',
    HostController host when host.peer != null => '本机正在共享',
    HostController host when host.directoryStatus == 'online' =>
      '本机可被控 · ID 在线',
    HostController host when host.endpoint != null =>
      '本机可被控 · ${LanTarget.fromInput(host.endpoint!, host.settings.port).port}',
    HostController host when host.loading => '正在准备本机接收',
    HostController host when host.directoryStatus == 'connecting' =>
      '正在连接 ID 服务',
    _ => '本机接收未就绪',
  };

  @override
  Widget build(BuildContext context) => Scaffold(
    body: SafeArea(
      child: FutureBuilder<String?>(
        future: _version,
        builder: (context, version) => LayoutBuilder(
          builder: (context, size) => Row(
            children: [
              WorkspaceSidebar(
                destination: _page,
                onSelect: _selectPage,
                compact: size.maxWidth < 775,
                online: _online,
                status: _status,
                version: version.data,
                sessions: _wall.count,
                onlineDevices: _availableDevices,
              ),
              Expanded(child: _workspace(version.data)),
            ],
          ),
        ),
      ),
    ),
  );

  Widget _workspace(String? version) {
    // Keep the assistance draft in the tree while other pages are active.
    return Stack(
      fit: StackFit.expand,
      children: [
        Offstage(
          offstage: _page != WorkspaceDestination.assist,
          child: TickerMode(
            enabled: _page == WorkspaceDestination.assist,
            child: AssistPage(
              active: _page == WorkspaceDestination.assist,
              host: _host,
              validator: widget.validator,
              connecting: _prompting,
              onConnect: (target) => _connect(input: target),
              onReceiverChanged: _changeReceiver,
              onSettings: () => _settings(SettingsCategory.network),
            ),
          ),
        ),
        if (_page != WorkspaceDestination.assist)
          switch (_page) {
            WorkspaceDestination.devices => DevicesPage(
              host: _host,
              version: version,
              devices: _history.devices,
              discovered: _discovery.devices,
              discoveryState: _discovery.state,
              presence: _devicePresence,
              isOpen: _isOpen,
              refreshing: _history.refreshing || _discovery.scanning,
              onRefresh: widget.desktop == null ? null : _refreshDevices,
              onAdd: () => _selectPage(WorkspaceDestination.assist),
              onConnect: (device) => _connect(recent: device),
              onAction: _editRecent,
            ),
            WorkspaceDestination.settings => SettingsPage(
              category: _settingsCategory,
              onCategory: (value) => setState(() => _settingsCategory = value),
              preferences: _preferences,
              host: _host,
              saving: _saving || _loadingPreferences || widget.desktop == null,
              onSave: (settings) async {
                await _savePreferences(settings);
              },
              onAdvanced: _openSettings,
              onReceiverChanged: _changeReceiver,
              onResetPresets: _clearPresets,
              onTemporaryPassword: _temporaryPassword,
              onSaveProxy: (proxy, password) => _savePreferences(
                _preferences.withValue('proxy', proxy),
                proxyPassword: password,
                reloadProxy: true,
              ),
            ),
            WorkspaceDestination.feedback => FeedbackPage(
              host: _host,
              mediaReports: _wall.mediaReports,
            ),
            WorkspaceDestination.wall => WallPage(
              wall: _wall,
              onConnect: _quickConnect,
              onTransfer: _openTransfers,
            ),
            WorkspaceDestination.transfer => TransferPage(
              wall: _wall,
              queue: _transfers,
              preferredViewer: _transferViewer,
              downloadRoot: _host?.settings.downloadRoot,
            ),
            WorkspaceDestination.assist => const SizedBox.shrink(),
          },
      ],
    );
  }
}
