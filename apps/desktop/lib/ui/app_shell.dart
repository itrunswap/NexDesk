import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../assist/assist_page.dart';
import '../assist/temporary_password_dialog.dart';
import '../connection/desktop_settings.dart';
import '../connection/device_id.dart';
import '../connection/desktop_version.dart';
import '../connection/directory_origin.dart';
import '../connection/session_permissions.dart';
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
import '../lan/session_tools.dart';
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
import 'components/nd_components.dart';
import 'theme/nd_theme_controller.dart';
import 'window_title_bar.dart';
import 'workspace_sidebar.dart';

part 'workspace_commands.dart';

class AppShell extends StatefulWidget {
  const AppShell({
    super.key,
    required this.validator,
    this.desktop,
    this.appearance,
    this.defaultDirectory = defaultDirectoryOrigin,
  });

  final TargetValidator? validator;
  final NativeDesktop? desktop;
  final NdThemeController? appearance;
  final String defaultDirectory;

  @override
  State<AppShell> createState() => _AppShellState();
}

class _AppShellState extends State<AppShell> {
  late final _version = loadDesktopVersion();
  final _location = ValueNotifier(WorkspaceDestination.assist);
  WorkspaceDestination get _page => _location.value;
  late final _appearance = widget.appearance ?? NdThemeController();
  final _settingsCategory = ValueNotifier(SettingsCategory.display);
  final _settingsChanges = ValueNotifier(0);
  final _connecting = ValueNotifier(false);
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
  late final _wall = WallController(
    widget.desktop,
    onEnded: _sessionEnded,
    appearance: () => _appearance.value,
  );
  late final _transfers = BulkTransferQueue(widget.desktop?.collaboration);
  int? _transferViewer;
  Timer? _devicePresenceTimer;
  bool _saving = false;
  bool _loadingPreferences = true;
  bool _paletteOpen = false;
  late final OnKeyEventCallback _globalCommandHandler = _commandKey;
  ({bool id, bool lan})? _receiverModes;
  ({String origin, Completer<bool> result})? _directoryRequest;
  late final _devicesUpdates = Listenable.merge([
    _host,
    _history,
    _discovery,
    _wall,
    _connecting,
  ]);
  late final _sidebarUpdates = Listenable.merge([
    _devicesUpdates,
    _location,
    _transfers,
  ]);
  late final _commandUpdates = Listenable.merge([
    _devicesUpdates,
    _settingsChanges,
    _connecting,
  ]);
  late final _assistUpdates = Listenable.merge([
    _host,
    _connecting,
    _settingsChanges,
  ]);
  late final _settingsUpdates = Listenable.merge([
    _host,
    _settingsCategory,
    _settingsChanges,
  ]);
  late final _feedbackUpdates = Listenable.merge([_host, _wall]);

  @override
  void initState() {
    super.initState();
    FocusManager.instance.addEarlyKeyEventHandler(_globalCommandHandler);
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
    FocusManager.instance.removeEarlyKeyEventHandler(_globalCommandHandler);
    _directoryRequest?.result.complete(false);
    _history.dispose();
    _discovery.dispose();
    _devicePresenceTimer?.cancel();
    _transfers.dispose();
    _wall.dispose();
    if (widget.desktop != null) SessionWindow.onClosed(null);
    _host?.removeListener(_hostChanged);
    _host?.dispose();
    _settingsCategory.dispose();
    _settingsChanges.dispose();
    _connecting.dispose();
    _location.dispose();
    if (widget.appearance == null) _appearance.dispose();
    super.dispose();
  }

  void _sessionEnded(String? issue) {
    if (!mounted) return;
    if (issue != null) _notice(issue);
    unawaited(_history.load());
  }

  void _hostChanged() {
    if (!mounted) return;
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

  Future<bool> _chooseDirectory(String directory) async {
    final host = _host;
    if (host == null || host.loading) return false;
    if (host.sources.isEmpty) {
      await host.refreshDevices();
      if (!mounted) return false;
    }
    final result = Completer<bool>();
    _directoryRequest = (origin: directory, result: result);
    _settings(SettingsCategory.network);
    _settingsChanges.value++;
    return result.future;
  }

  void _finishDirectoryRequest(bool applied) {
    final request = _directoryRequest;
    if (request == null) return;
    _directoryRequest = null;
    request.result.complete(applied);
    _settingsChanges.value++;
  }

  Future<void> _connect({
    RecentDevice? recent,
    AssistTarget? input,
    DeviceConnectionMode? mode,
  }) async {
    if (_connecting.value || (recent == null && input == null)) return;
    _connecting.value = true;
    try {
      await _connectTarget(recent, input, mode);
    } finally {
      if (mounted) _connecting.value = false;
    }
  }

  Future<void> _connectTarget(
    RecentDevice? recent,
    AssistTarget? input,
    DeviceConnectionMode? mode,
  ) async {
    final byIp = input?.lan ?? (recent?.origin == null);
    final host = _host;
    final validator = widget.validator;
    final desktop = widget.desktop;
    if (validator == null || desktop == null) {
      _notice('当前构建未加载远控核心。');
      return;
    }
    if ((recent == null ? null : _wall.sessionFor(recentTarget(recent)))
        case final existing?) {
      await _openDeviceSession(existing, mode);
      return;
    }
    final oldDirectory = recent?.origin;
    if (oldDirectory != null && oldDirectory != host?.directoryOrigin) {
      final change = await NdModal.show<bool>(
        context,
        builder: (context) => NdModal(
          title: '切换连接服务？',
          actions: [
            NdButton(
              variant: NdButtonVariant.ghost,
              onPressed: () => Navigator.pop(context),
              child: const Text('取消'),
            ),
            NdButton(
              variant: NdButtonVariant.accent,
              onPressed: () => Navigator.pop(context, true),
              child: const Text('打开设置'),
            ),
          ],
          child: Text('此设备登记在 $oldDirectory。可在设置中切换至该服务。'),
        ),
      );
      if (!mounted || change != true || !await _chooseDirectory(oldDirectory)) {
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
    if (_wall.sessionFor(target) case final existing?) {
      await _openDeviceSession(existing, mode);
      return;
    }
    if (_wall.isFull) {
      _notice('已打开 16 路会话，请先断开一项。');
      return;
    }
    if (!mounted) return;
    final label =
        recent?.label ??
        (byIp ? LanTarget(address, portText).endpoint : address);
    final settings = host?.settings ?? const DesktopSettings();
    final permissions = _outgoingPermissions(settings.permissions, mode: mode);
    final collaboration = desktop.collaboration != null;
    final saved =
        _preferences.savePasswords &&
        (recent?.remembered ?? _history.remembered(target));
    final ConnectionPassword? password;
    final supplied = input?.code.isNotEmpty ?? false;
    if (supplied || saved) {
      password = ConnectionPassword.request(
        permissions: permissions,
        offersCollaboration: collaboration,
        code: input?.code ?? '',
        security: input?.security ?? false,
        remember: _preferences.savePasswords && (input?.remember ?? true),
        stored: !supplied && saved,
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
    final launch = await NdModal.show<SessionWindowLaunch>(
      context,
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
    if (_wall.sessionFor(target) case final session? when mode != null) {
      await _openDeviceSession(session, mode, joined: true);
    } else {
      _selectPage(WorkspaceDestination.wall, keepFocus: true);
    }
    await _history.load();
  }

  static final _fileCapabilities =
      CollaborationCapability.fileRead.bit |
      CollaborationCapability.fileWrite.bit;

  bool get _canRequestFiles =>
      widget.desktop?.collaboration != null &&
      (_host?.settings.permissions.outgoing ?? SessionPermissions.everyday)
                  .effectiveCapabilities &
              _fileCapabilities !=
          0;

  DesktopPermissions _outgoingPermissions(
    DesktopPermissions settings, {
    DeviceConnectionMode? mode,
  }) {
    final clipboard = _preferences.get<bool>('clipboard');
    final bit = CollaborationCapability.clipboard.bit;
    final capabilities = settings.outgoing.capabilities;
    final configured = switch (clipboard) {
      true => capabilities | bit,
      false => capabilities & ~bit,
      null => capabilities,
    };
    final outgoing = switch (mode) {
      DeviceConnectionMode.control => SessionPermissions(
        control: true,
        capabilities: configured,
      ),
      DeviceConnectionMode.view => SessionPermissions(
        control: false,
        capabilities: configured & SessionPermissions.viewing.capabilities,
      ),
      DeviceConnectionMode.files => SessionPermissions(
        control: false,
        capabilities: configured & _fileCapabilities,
      ),
      _ => SessionPermissions(
        control: settings.outgoing.control,
        capabilities: configured,
      ),
    };
    return DesktopPermissions(
      deviceAuthorization: settings.deviceAuthorization,
      incoming: settings.incoming,
      outgoing: outgoing,
    );
  }

  Future<void> _openDeviceSession(
    WallSession session,
    DeviceConnectionMode? mode, {
    bool joined = false,
  }) async {
    if (mode == null || session.inWindow) {
      _focusSession(session.target);
      return;
    }
    if (session.handoff) return;
    session.poll(inspectHidden: true);
    switch (mode) {
      case DeviceConnectionMode.files:
        if (!session.canSendFiles) {
          if (joined) _focusSession(session.target);
          _notice('被控端尚未授权文件传输。');
          return;
        }
        session.release();
        _openTransfers(session);
      case DeviceConnectionMode.window:
        if (!await _wall.popOut(session) && mounted) {
          _focusSession(session.target);
          _notice('无法打开独立窗口，会话仍在屏幕墙。');
        }
      case DeviceConnectionMode.view:
        session.setControlPaused(true);
        _focusSession(session.target);
      case DeviceConnectionMode.control:
        session.setControlPaused(false);
        _focusSession(session.target);
        if (!joined && !session.info.canInput) {
          await SessionToolActions(context, session).requestControl();
        }
    }
  }

  bool _focusSession(SessionTarget target) {
    if (!_wall.openTarget(target)) return false;
    _selectPage(WorkspaceDestination.wall, keepFocus: true);
    return true;
  }

  Future<void> _quickConnect() async {
    if (_connecting.value) return;
    final target = await NdModal.show<QuickConnectTarget>(
      context,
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
  }) => NdModal.show<String>(
    context,
    builder: (context) =>
        _EditLabelDialog(title: title, value: value, limit: limit, hint: hint),
  );

  Future<bool> _confirmRemoval(String label) async =>
      await NdModal.show<bool>(
        context,
        builder: (context) => NdModal(
          title: '移除近期记录？',
          actions: [
            NdButton(
              variant: NdButtonVariant.ghost,
              onPressed: () => Navigator.pop(context, false),
              child: const Text('取消'),
            ),
            NdButton(
              variant: NdButtonVariant.accent,
              onPressed: () => Navigator.pop(context, true),
              child: const Text('移除'),
            ),
          ],
          child: Text('将移除 $label 的记录、已保存密码和设备身份。'),
        ),
      ) ==
      true;

  Future<void> _loadPreferences(NativeDesktop desktop) async {
    try {
      final value = await desktop.local({'operation': 'workspace_preferences'});
      if (mounted) {
        _preferences = WorkspacePreferences.fromJson(value);
        _appearance.apply(_preferences);
      }
    } on StateError {
      // An older native library can continue using its existing defaults.
    } finally {
      if (mounted) {
        _loadingPreferences = false;
        _settingsChanges.value++;
      }
    }
  }

  Future<bool> _savePreferences(
    WorkspacePreferences settings, {
    String? proxyPassword,
    bool reloadProxy = false,
  }) async {
    final native = widget.desktop;
    if (_saving || _loadingPreferences || native == null) return false;
    _saving = true;
    _settingsChanges.value++;
    try {
      final result = await native.local({
        'operation': 'save_workspace_preferences',
        'settings': settings.toJson(),
        'proxy_password': ?proxyPassword,
      });
      if (mounted) {
        _preferences = WorkspacePreferences.fromJson(result);
        _appearance.apply(_preferences);
        if (reloadProxy) {
          _host?.reloadDirectoryProxy();
          unawaited(_history.refresh());
        }
      }
      return true;
    } on StateError catch (error) {
      if (mounted) {
        _notice(error is LocalSettingsIssue ? error.toString() : '无法保存工作台设置。');
      }
      return false;
    } finally {
      if (mounted) {
        _saving = false;
        _settingsChanges.value++;
      }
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
    final confirm = await NdModal.show<bool>(
      context,
      builder: (context) => NdModal(
        title: '还原所有设备的连接预设？',
        actions: [
          NdButton(
            variant: NdButtonVariant.ghost,
            onPressed: () => Navigator.pop(context),
            child: const Text('取消'),
          ),
          NdButton(
            variant: NdButtonVariant.accent,
            onPressed: () => Navigator.pop(context, true),
            child: const Text('还原'),
          ),
        ],
        child: const Text('下次连接将使用全局显示和画质设置。'),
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
    if (host == null || !mounted) return;
    final saved = await applyReceiverSettings(context, host, settings);
    final proposed = _directoryRequest?.origin;
    if (mounted &&
        saved &&
        proposed != null &&
        settings.activeDirectory(host.defaultDirectory) == proposed) {
      _finishDirectoryRequest(host.directoryOrigin == proposed);
    }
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

  void _notice(String message) => NdToastOverlay.show(context, message);

  void _selectPage(WorkspaceDestination page, {bool keepFocus = false}) {
    if (page == _page) {
      if (page == WorkspaceDestination.wall && !keepFocus) _wall.back();
      return;
    }
    FocusManager.instance.primaryFocus?.unfocus();
    if (page != WorkspaceDestination.transfer) _transferViewer = null;
    if (page != WorkspaceDestination.settings) _finishDirectoryRequest(false);
    _location.value = page;
    _wall.show(page == WorkspaceDestination.wall);
    _updateDiscovery();
    _devicePresenceTimer?.cancel();
    _devicePresenceTimer = null;
    if (page == WorkspaceDestination.devices && widget.desktop != null) {
      unawaited(_history.refresh());
      _devicePresenceTimer = Timer.periodic(const Duration(seconds: 30), (_) {
        if (WidgetsBinding.instance.lifecycleState ==
            AppLifecycleState.resumed) {
          unawaited(_history.refresh());
        }
      });
    }
  }

  void _updateDiscovery() => _discovery.configure(
    showing: _page == WorkspaceDestination.devices || _paletteOpen,
    enabled: _host?.settings.lanDiscoveryDisabled != true,
    network: _host?.interfaces.join(','),
  );

  void _openTransfers(WallSession? session) {
    _transferViewer = session?.viewer;
    _selectPage(WorkspaceDestination.transfer);
  }

  void _settings(SettingsCategory category) {
    _settingsCategory.value = category;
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
    HostController _ when !_receiverEnabled => '已关闭入站连接',
    HostController host when host.directoryStatus == 'connecting' =>
      '正在连接 ID 服务',
    _ => '本机接收未就绪',
  };

  bool get _canToggleReceiver => switch (_host) {
    final host? => !host.loading && !host.applying,
    _ => false,
  };

  bool get _receiverEnabled => switch (_host) {
    final host? =>
      host.settingsDraft.lanAllowed ||
          (host.directoryOrigin != null &&
              !host.settingsDraft.idReceiveDisabled),
    _ => false,
  };

  Future<void> _toggleReceiver(bool enabled) async {
    final host = _host;
    if (host == null || !_canToggleReceiver || enabled == _receiverEnabled) {
      return;
    }
    final settings = host.settingsDraft;
    if (!enabled) {
      _receiverModes = (
        id: !settings.idReceiveDisabled,
        lan: settings.lanAllowed,
      );
      await _changeReceiver(
        settings.withLanListener(lanAllowed: false, idReceiveDisabled: true),
      );
    } else {
      final previous = _receiverModes;
      final hasDirectory = host.directoryOrigin != null;
      final id = hasDirectory && (previous?.id ?? true);
      final lan = previous?.lan == true || !id;
      await _changeReceiver(
        settings.withLanListener(lanAllowed: lan, idReceiveDisabled: !id),
      );
    }
  }

  bool get _canChangeTheme => !_saving && !_loadingPreferences;

  Future<void> _saveAppearance(WorkspacePreferences preferences) async {
    if (!_canChangeTheme) return;
    final changes = _preferences.withThemeMode(preferences.themeMode);
    if (widget.desktop != null) {
      await _savePreferences(changes);
    } else {
      _preferences = changes;
      _appearance.apply(changes);
      _settingsChanges.value++;
    }
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    body: SafeArea(
      child: FutureBuilder<String?>(
        future: _version,
        builder: (context, version) => LayoutBuilder(
          builder: (context, size) {
            final compact = size.maxWidth < 760;
            final desktop = Row(
              children: [
                ListenableBuilder(
                  listenable: _sidebarUpdates,
                  builder: (context, _) => WorkspaceSidebar(
                    destination: _page,
                    onSelect: _selectPage,
                    compact: compact,
                    online: _online,
                    status: _status,
                    identity: _host?.directoryDevice ?? _host?.endpoint,
                    receiverEnabled: _receiverEnabled,
                    onReceiverChanged: _canToggleReceiver
                        ? _toggleReceiver
                        : null,
                    onCommands: _showCommands,
                    version: version.data,
                    sessions: _wall.count,
                    onlineDevices: _availableDevices,
                    transfers: _transfers.jobs
                        .where((job) => !job.terminal)
                        .length,
                  ),
                ),
                Expanded(
                  child: ListenableBuilder(
                    listenable: _location,
                    builder: (_, _) => _workspace(version.data),
                  ),
                ),
              ],
            );
            if (Theme.of(context).platform != TargetPlatform.windows) {
              return desktop;
            }
            return Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                WindowTitleBar(
                  sidebarWidth: compact
                      ? WorkspaceSidebar.compactWidth
                      : WorkspaceSidebar.wideWidth,
                ),
                Expanded(child: desktop),
              ],
            );
          },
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
            child: ListenableBuilder(
              listenable: _assistUpdates,
              builder: (context, _) => AssistPage(
                active: _page == WorkspaceDestination.assist,
                rememberPasswords: _preferences.savePasswords,
                host: _host,
                validator: widget.validator,
                connecting: _connecting.value,
                onConnect: (target) => _connect(input: target),
                onReceiverChanged: _changeReceiver,
                onSettings: () => _settings(SettingsCategory.network),
              ),
            ),
          ),
        ),
        if (_page != WorkspaceDestination.assist)
          switch (_page) {
            WorkspaceDestination.devices => ListenableBuilder(
              listenable: _devicesUpdates,
              builder: (context, _) => DevicesPage(
                host: _host,
                devices: _history.devices,
                discovered: _discovery.devices,
                presence: _devicePresence,
                sessionFor: (device) => _wall.sessionFor(recentTarget(device)),
                canRequestFiles: _canRequestFiles,
                connecting: _connecting.value,
                onAdd: _quickConnect,
                onConnect: (device, mode) =>
                    _connect(recent: device, mode: mode),
                onAction: _editRecent,
              ),
            ),
            WorkspaceDestination.settings => ListenableBuilder(
              listenable: _settingsUpdates,
              builder: (context, _) => SettingsPage(
                category: _settingsCategory.value,
                onCategory: (value) => _settingsCategory.value = value,
                preferences: _preferences,
                appearanceSaving: !_canChangeTheme,
                onAppearanceChanged: _saveAppearance,
                host: _host,
                saving:
                    _saving || _loadingPreferences || widget.desktop == null,
                onSave: (settings) async {
                  await _savePreferences(settings);
                },
                onReceiverChanged: _changeReceiver,
                onResetPresets: _clearPresets,
                onTemporaryPassword: _temporaryPassword,
                suggestedDirectory: _directoryRequest?.origin,
                onCancelDirectory: _directoryRequest == null
                    ? null
                    : () => _finishDirectoryRequest(false),
                onSaveProxy: (proxy, password) => _savePreferences(
                  _preferences.withValue('proxy', proxy),
                  proxyPassword: password,
                  reloadProxy: true,
                ),
              ),
            ),
            WorkspaceDestination.feedback => ListenableBuilder(
              listenable: _feedbackUpdates,
              builder: (context, _) =>
                  FeedbackPage(host: _host, mediaReports: _wall.mediaReports),
            ),
            WorkspaceDestination.wall => WallPage(
              wall: _wall,
              onConnect: _quickConnect,
              onTransfer: _openTransfers,
            ),
            WorkspaceDestination.transfer => ListenableBuilder(
              listenable: _host ?? const AlwaysStoppedAnimation(null),
              builder: (context, _) => TransferPage(
                wall: _wall,
                queue: _transfers,
                preferredViewer: _transferViewer,
                downloadRoot: _host?.settings.downloadRoot,
              ),
            ),
            WorkspaceDestination.assist => const SizedBox.shrink(),
          },
      ],
    );
  }
}

class _EditLabelDialog extends StatefulWidget {
  const _EditLabelDialog({
    required this.title,
    required this.value,
    required this.limit,
    this.hint,
  });

  final String title, value;
  final int limit;
  final String? hint;

  @override
  State<_EditLabelDialog> createState() => _EditLabelDialogState();
}

class _EditLabelDialogState extends State<_EditLabelDialog> {
  late final _text = TextEditingController(text: widget.value);

  @override
  void dispose() {
    _text.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => NdModal(
    title: widget.title,
    actions: [
      NdButton(
        variant: NdButtonVariant.ghost,
        onPressed: () => Navigator.pop(context),
        child: const Text('取消'),
      ),
      NdButton(
        variant: NdButtonVariant.accent,
        onPressed: () => Navigator.pop(context, _text.text),
        child: const Text('保存'),
      ),
    ],
    child: NdInput(
      controller: _text,
      autofocus: true,
      hint: widget.hint,
      inputFormatters: [LengthLimitingTextInputFormatter(widget.limit)],
      onSubmitted: (text) => Navigator.pop(context, text),
    ),
  );
}
