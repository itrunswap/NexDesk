import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../assist/connection_mode_menu.dart';
import '../connection/desktop_maintenance.dart';
import '../connection/desktop_settings.dart';
import '../connection/directory_origin.dart';
import '../connection/permission_profile_picker.dart';
import '../connection/session_permissions.dart';
import '../connection/video_quality.dart';
import '../connection/video_quality_fields.dart';
import '../lan/host_controller.dart';
import '../lan/native_collaboration.dart';
import '../preview/native_preview.dart';
import '../ui/components/nd_components.dart';
import '../ui/theme/nd_theme.dart';
import 'workspace_preferences.dart';

part 'settings_controls.dart';
part 'settings_editors.dart';
part 'settings_receiver.dart';

enum SettingsCategory {
  appearance('外观', Icons.palette_outlined),
  display('显示与画质', Icons.desktop_windows_outlined),
  input('键鼠与快捷键', Icons.keyboard_outlined),
  security('安全与授权', Icons.key_outlined),
  network('网络与代理', Icons.lan_outlined);

  const SettingsCategory(this.label, this.icon);
  final String label;
  final IconData icon;
}

class SettingsPage extends StatelessWidget {
  const SettingsPage({
    super.key,
    required this.category,
    required this.onCategory,
    required this.preferences,
    required this.host,
    required this.saving,
    required this.onSave,
    required this.onReceiverChanged,
    required this.onResetPresets,
    required this.onSaveProxy,
    required this.onTemporaryPassword,
    this.suggestedDirectory,
    this.onCancelDirectory,
    this.onAppearanceChanged,
    this.appearanceSaving,
  });

  final SettingsCategory category;
  final ValueChanged<SettingsCategory> onCategory;
  final WorkspacePreferences preferences;
  final HostController? host;
  final bool saving;
  final Future<void> Function(WorkspacePreferences) onSave;
  final Future<void> Function(DesktopSettings) onReceiverChanged;
  final VoidCallback onResetPresets, onTemporaryPassword;
  final VoidCallback? onCancelDirectory;
  final Future<void> Function(WorkspacePreferences)? onAppearanceChanged;
  final bool? appearanceSaving;
  final String? suggestedDirectory;
  final Future<bool> Function(Map<String, Object?>, String?) onSaveProxy;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(NdSpace.xl, NdSpace.md, NdSpace.xl, 0),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: NdSpace.md,
      children: [
        Row(
          spacing: NdSpace.sm,
          children: [
            Expanded(
              child: Text(
                '设置',
                style: NdTextStyle.title.copyWith(color: context.nd.text),
              ),
            ),
            NdButton(
              icon: Icons.refresh,
              onPressed: saving ? null : () => _restore(context),
              child: const Text('恢复默认设置'),
            ),
          ],
        ),
        if (suggestedDirectory case final directory?)
          NdCard(
            padding: const EdgeInsets.all(NdSpace.sm),
            child: Row(
              spacing: NdSpace.sm,
              children: [
                Expanded(
                  child: Text('保存后继续连接到 $directory', style: NdTextStyle.body),
                ),
                NdButton(
                  variant: NdButtonVariant.ghost,
                  onPressed: onCancelDirectory,
                  child: const Text('取消切换'),
                ),
              ],
            ),
          ),
        Expanded(child: _layout()),
      ],
    ),
  );

  Widget _layout() => LayoutBuilder(
    builder: (context, size) {
      final compact = size.maxWidth < 552;
      final menu = NdCard(
        padding: const EdgeInsets.all(NdSpace.sm),
        child: compact
            ? Wrap(
                spacing: NdSpace.xs,
                runSpacing: NdSpace.xs,
                children: _categories(compact),
              )
            : Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                spacing: NdSpace.xs,
                children: _categories(compact),
              ),
      );
      final networkVisible = category == SettingsCategory.network;
      final main = Stack(
        fit: StackFit.expand,
        children: [
          Offstage(
            offstage: !networkVisible,
            child: ExcludeFocus(
              excluding: !networkVisible,
              child: TickerMode(
                enabled: networkVisible,
                child: _section(context, SettingsCategory.network),
              ),
            ),
          ),
          if (!networkVisible) _section(context, category),
        ],
      );
      return compact
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                menu,
                const SizedBox(height: NdSpace.md),
                Expanded(child: main),
              ],
            )
          : Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                SizedBox(width: 184, child: menu),
                const SizedBox(width: NdSpace.lg),
                Expanded(child: main),
              ],
            );
    },
  );

  Widget _section(BuildContext context, SettingsCategory section) =>
      SingleChildScrollView(
        key: PageStorageKey(section),
        padding: const EdgeInsets.only(bottom: NdSpace.xxl),
        child: Align(
          alignment: Alignment.topLeft,
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 760),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: _groups(context, section),
            ),
          ),
        ),
      );

  List<Widget> _categories(bool compact) => [
    for (final item in SettingsCategory.values)
      NdButton(
        key: ValueKey('settings-category-${item.name}'),
        variant: NdButtonVariant.navigation,
        size: compact ? NdButtonSize.sm : NdButtonSize.md,
        expand: !compact,
        active: item == category,
        icon: item.icon,
        onPressed: () => onCategory(item),
        child: Text(item.label, overflow: TextOverflow.ellipsis),
      ),
  ];

  List<Widget> _groups(BuildContext context, SettingsCategory section) {
    final host = this.host;
    final config = host?.settingsDraft;
    final proxy =
        preferences.get<Map>('proxy')?.cast<String, Object?>() ??
        const <String, Object?>{};
    final fileMask =
        CollaborationCapability.fileRead.bit |
        CollaborationCapability.fileWrite.bit;
    final trustedOnly = config?.approvalPolicy == ApprovalPolicy.trustedOnly;
    final canApply =
        !saving &&
        host != null &&
        !host.loading &&
        !host.applying &&
        config != null;
    return switch (section) {
      SettingsCategory.appearance => [_themeSettings()],
      SettingsCategory.display => [
        _group('全局连接设置', '为新会话配置默认窗口与单设备预设', [
          _toggle(
            '默认远控界面展示',
            '新会话在窗口模式或全屏模式打开。',
            'fullscreen',
            selector: const ['窗口模式', '全屏模式'],
          ),
          _row(
            '记住上次连接预设',
            '复用在该设备的会话中确认过的显示和画质偏好。',
            Wrap(
              spacing: 8,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                NdButton(
                  variant: NdButtonVariant.ghost,
                  onPressed: saving ? null : onResetPresets,
                  child: const Text('还原配置'),
                ),
                NdSwitch(
                  value: preferences.rememberPresets,
                  label: '记住上次连接预设',
                  onChanged: saving
                      ? null
                      : (value) => _set('remember_presets', value),
                ),
              ],
            ),
          ),
        ]),
        _group('常规设置', '传输画质、分辨率和声音', [
          _select<int>(
            '新连接默认画质',
            '设备已有预设时优先使用预设。当前连接可在会话工具栏调整画质。',
            'quality',
            preferences.get<int>('quality') ?? 0,
            const {0: '自动', 1: '流畅', 2: '高清', 3: '超清', 4: '原画'},
          ),
          _toggle(
            '画面窗口适配',
            '自动缩放适配窗口。原始比例按物理像素 1:1 显示。',
            'actual_pixels',
            selector: const ['自动缩放', '原始比例'],
          ),
          _select<int>(
            '画面刷新率',
            '选择新会话的帧率上限。实际帧率取决于被控端显示器、编码与网络。',
            'fps',
            preferences.get<int>('fps') ?? (config?.fps == 60 ? 60 : 30),
            const {
              30: '30Hz',
              60: '60Hz',
              144: '144Hz',
              160: '160Hz',
              240: '240Hz',
            },
          ),
          _toggle(
            '屏幕分辨率',
            '自适应使用已授权的物理显示模式，应用前可预览并回滚。',
            'match_local_resolution',
            selector: const ['跟随被控分辨率', '自适应本机分辨率'],
          ),
          _toggle('极速刷新模式', '新会话优先实时视频，暂停静止画面的无损补传。', 'low_latency'),
          _phase('被控静音运行', '保留远端音轨，同时静音被控电脑的本地扬声器。'),
          _toggle(
            '本机播放被控声音',
            '会话获得音频授权时，决定本机是否默认播放。',
            'play_sound',
            fallback: true,
          ),
          _toggle(
            '真彩 4:4:4',
            '两端支持时保留彩色小字和细线的完整色度。流畅画质默认关闭。',
            'chroma_444',
            fallback:
                preferences.get<int>('quality') != 1 &&
                (preferences.get<int>('quality') != null ||
                    config?.quality != 'smooth'),
          ),
          _phase('虚拟屏幕', '启用具有独立分辨率的虚拟显示器。'),
        ]),
        _group('安全与交互', '远控期间的本地操作偏好', [
          _phase('隐私屏', '远控期间遮蔽被控端物理画面，断开时恢复。'),
          _toggle(
            '同步剪贴板',
            '为新会话默认请求文本剪贴板权限，由被控端授权。',
            'clipboard',
            fallback:
                (config?.permissions.outgoing.capabilities ?? 0) &
                    CollaborationCapability.clipboard.bit !=
                0,
          ),
          _phase('缩放鼠标', '根据被控分辨率调整本机远控光标大小。'),
        ]),
        _group('高级设置', '视频路径与带宽上限', [
          _toggle('固定帧率', '新会话在被控画面静止时继续按目标帧率提交画面。', 'fixed_fps'),
          _phase('渲染加速', '选择会话的本机渲染加速路径。'),
          _phase('垂直同步', '按本机显示器的刷新时机呈现画面。'),
          _phase('硬解优先', '选择本机作为主控端时的视频解码路径。'),
          _select<int>(
            '带宽限制',
            '限制单路远控视频的目标码率。自动时根据画质、分辨率和网络选择。',
            'bandwidth',
            preferences.get<int>('bandwidth') ?? 0,
            const {
              0: '按画质自动',
              1: '1 Mbps',
              3: '3 Mbps',
              5: '5 Mbps',
              10: '10 Mbps',
              20: '20 Mbps',
              30: '30 Mbps',
              40: '40 Mbps',
              50: '50 Mbps',
            },
          ),
          _row(
            '静帧无损',
            '新版桌面两端会在静止时补回原始 RGB 像素。流畅模式或低于 4 Mbps 的手动上限会暂停补图。',
            const Text('自动'),
          ),
          _slider(
            '锐化调整',
            '100% 保留原始边缘。调低可柔化，调高可增强。会话菜单可立即调整当前画面。',
            'sharpness',
            0,
            300,
            100,
          ),
        ]),
        if (config != null) ...[
          _group('被控端编码', '设置新来访会话的编码偏好', [
            _row(
              '编码格式',
              '由两端协商可用格式。',
              NdSelect<DesktopVideoCodec>(
                width: 216,
                value: config.videoCodec,
                options: {
                  for (final item in DesktopVideoCodec.values) item: item.label,
                },
                onChanged: !canApply
                    ? null
                    : (value) {
                        if (value != null) {
                          onReceiverChanged(
                            config.withLanListener(videoCodec: value),
                          );
                        }
                      },
              ),
            ),
            _row(
              '硬编优先',
              '本机作为被控端时优先使用硬件编码器。',
              NdSwitch(
                value: !config.softwareEncoding,
                label: '硬编优先',
                onChanged: !canApply
                    ? null
                    : (value) => onReceiverChanged(
                        config.withLanListener(softwareEncoding: !value),
                      ),
              ),
            ),
          ]),
          if (canApply)
            _group('兼容画质参数', '工作台未指定的画质参数从这里读取', [
              ExpansionTile(
                tilePadding: EdgeInsets.zero,
                title: const Text('传输分辨率、帧率和码率上限'),
                children: [
                  VideoQualityFields(
                    value: config.videoQuality,
                    onChanged: (value) => onReceiverChanged(
                      config.withLanListener(videoQuality: value),
                    ),
                  ),
                ],
              ),
            ]),
        ],
      ],
      SettingsCategory.input => [
        _group('键盘设置', '远控窗口聚焦时生效', [
          _toggle(
            '转发系统组合键',
            '转发应用收到的组合键，先由系统处理的快捷键仍由本机处理。',
            'forward_shortcuts',
            fallback: true,
          ),
          _toggle(
            '跨平台修饰键映射',
            '保留 Command 与 Ctrl 的映射偏好，设备系统识别接入后生效。',
            'map_modifiers',
            tag: '待接入',
          ),
          _toggle(
            '本地输入法直传（Unicode）',
            '在已授权的会话中允许使用本机输入法发送文本。',
            'unicode_input',
            fallback: true,
          ),
        ]),
        _group('鼠标设置', '调整发送给远端的鼠标事件', [
          _slider('滚轮滚动速度', '设置远端滚动倍率。', 'wheel_speed', 50, 200, 100),
          _toggle('反转滚轮方向', '在自然滚动与传统滚动之间切换。', 'invert_wheel'),
          _toggle('交换鼠标左右键', '交换远端鼠标主键和次键。', 'swap_buttons'),
        ]),
        _group('快捷键设置', '点击快捷键录制。焦点在远控窗口内时生效。', [
          for (final action in SessionShortcut.values)
            _row(
              action.label,
              switch (action) {
                SessionShortcut.wall => '从单屏专注视图返回屏幕墙。',
                SessionShortcut.synchronize => '在专注视图切换屏幕墙的群控同步。',
                SessionShortcut.windowsSecurity => '在已授权的会话中发送该组合键。',
                _ => '在当前远程桌面窗口使用。',
              },
              NdButton(
                onPressed: saving ? null : () => _record(context, action),
                child: Text(preferences.shortcut(action).label),
              ),
            ),
        ]),
      ],
      SettingsCategory.security => [
        _group('控制本设备时的验证方式', '与远程协助中的连接模式联动', [
          _VerificationModes(host),
          _row(
            '临时密码',
            '分别管理设备 ID 和局域网的六位访问码。',
            NdButton(
              onPressed: canApply ? onTemporaryPassword : null,
              child: const Text('设置临时密码'),
            ),
          ),
        ]),
        _group('凭据与访问策略', '连接密码保存在系统凭据库', [
          _toggle(
            '保存历史连接密码',
            '允许使用已保存的密码，并默认将本次成功的密码保存到系统凭据库。',
            'save_passwords',
            fallback: true,
          ),
          _row(
            '被控接入审批策略',
            (config?.approvalPolicy ?? ApprovalPolicy.manual).description,
            NdSelect<ApprovalPolicy>(
              width: 216,
              value: config?.approvalPolicy ?? ApprovalPolicy.manual,
              options: {
                for (final item in ApprovalPolicy.values) item: item.label,
              },
              onChanged: !canApply
                  ? null
                  : (value) {
                      if (value != null && value != config.approvalPolicy) {
                        onReceiverChanged(
                          config.withLanListener(approvalPolicy: value),
                        );
                      }
                    },
            ),
          ),
          _row(
            '允许远程文件传输',
            '在设置中的共享目录范围内授权浏览、上传和下载。',
            NdSwitch(
              value:
                  (config?.permissions.incoming.capabilities ?? 0) & fileMask !=
                  0,
              label: '允许远程文件传输',
              onChanged: !canApply
                  ? null
                  : (value) {
                      final permissions = config.permissions;
                      final bits = permissions.incoming.capabilities;
                      onReceiverChanged(
                        config.withLanListener(
                          permissions: DesktopPermissions(
                            outgoing: permissions.outgoing,
                            deviceAuthorization:
                                permissions.deviceAuthorization,
                            incoming: SessionPermissions(
                              control: permissions.incoming.control,
                              capabilities: value
                                  ? bits | fileMask
                                  : bits & ~fileMask,
                            ),
                          ),
                        ),
                      );
                    },
            ),
          ),
          _row(
            '允许远程终端（PTY）',
            trustedOnly ? '仅允许已授权设备时，关闭远程终端请求。' : '仅适用于设备 ID 会话。每次终端接入均单独授权。',
            NdSwitch(
              value: config?.allowShell == true,
              label: '允许远程终端（PTY）',
              onChanged: !canApply || trustedOnly
                  ? null
                  : (value) => onReceiverChanged(
                      config.withLanListener(allowShell: value),
                    ),
            ),
          ),
        ]),
        if (host != null && config != null)
          ..._receiverGroups(context, host, config, canApply),
      ],
      SettingsCategory.network => [
        if (suggestedDirectory == null)
          _group('网络代理设置', '代理密码保存在系统凭据库。', [
            _ProxySettings(
              key: ValueKey((
                proxy['enabled'],
                proxy['socks5'],
                proxy['host'],
                proxy['port'],
                proxy['username'],
              )),
              initial: proxy,
              saving: saving,
              onSave: onSaveProxy,
              onTest: switch (host?.directoryOrigin) {
                final String origin => () => host!.checkDirectory(origin),
                _ => null,
              },
            ),
          ]),
        _group('连接服务', '配置设备目录、局域网监听接口与端口', [
          _row(
            '局域网自动发现',
            '在设备页查找同一 IPv4 子网内的设备。开启局域网接收时，本机也可被发现。',
            NdSwitch(
              value: config?.lanDiscoveryDisabled != true,
              label: '局域网自动发现',
              onChanged: !canApply
                  ? null
                  : (value) => onReceiverChanged(
                      config.withLanListener(lanDiscoveryDisabled: !value),
                    ),
            ),
          ),
          if (host != null && config != null)
            _ConnectionSettings(
              key: ValueKey((
                config.useSelfHosted,
                config.directory,
                config.forceRelay,
                config.lanAllowed,
                config.address,
                config.port,
                suggestedDirectory,
              )),
              host: host,
              enabled: canApply,
              suggestedDirectory: suggestedDirectory,
              onSave: onReceiverChanged,
            ),
        ]),
      ],
    };
  }

  List<Widget> _receiverGroups(
    BuildContext context,
    HostController host,
    DesktopSettings config,
    bool enabled,
  ) {
    final permissions = config.permissions;
    return [
      _group('主控与被控权限', '每次来访的权限受被控端批准范围限制', [
        _row(
          '使用本机设备授权',
          '连接时提供本机身份供对端验证。',
          NdSwitch(
            label: '使用本机设备授权',
            value: permissions.deviceAuthorization,
            onChanged: enabled
                ? (value) => onReceiverChanged(
                    config.withLanListener(
                      permissions: DesktopPermissions(
                        outgoing: permissions.outgoing,
                        incoming: permissions.incoming,
                        deviceAuthorization: value,
                      ),
                    ),
                  )
                : null,
          ),
        ),
        if (enabled) ...[
          PermissionProfilePicker(
            key: ValueKey((
              'outgoing',
              permissions.outgoing.control,
              permissions.outgoing.capabilities,
            )),
            label: '默认请求权限',
            value: permissions.outgoing,
            onChanged: (value) => onReceiverChanged(
              config.withLanListener(
                permissions: DesktopPermissions(
                  outgoing: value,
                  incoming: permissions.incoming,
                  deviceAuthorization: permissions.deviceAuthorization,
                ),
              ),
            ),
          ),
          const SizedBox(height: 12),
          PermissionProfilePicker(
            key: ValueKey((
              'incoming',
              permissions.incoming.control,
              permissions.incoming.capabilities,
            )),
            label: '允许的权限上限',
            value: permissions.incoming,
            onChanged: (value) => onReceiverChanged(
              config.withLanListener(
                permissions: DesktopPermissions(
                  outgoing: permissions.outgoing,
                  incoming: value,
                  deviceAuthorization: permissions.deviceAuthorization,
                ),
              ),
            ),
          ),
        ],
        _row(
          '可信设备',
          '查看与撤销已有的设备授权。',
          NdButton(
            onPressed: enabled
                ? () => NdModal.show<void>(
                    context,
                    builder: (_) => TrustedDevicesDialog(host: host),
                  )
                : null,
            child: const Text('管理可信设备'),
          ),
        ),
      ]),
      _group('屏幕与文件共享', '选择共享来源及文件接收范围', [
        _row(
          '初始共享来源',
          '用于新来访会话。',
          NdSelect<String>(
            width: 216,
            value: config.source,
            options: {
              '': '自动选择显示器',
              for (final source in host.sources) source.id: source.label,
              if (config.source.isNotEmpty &&
                  !host.sources.any((source) => source.id == config.source))
                config.source: '之前的显示器暂不可用',
            },
            onChanged: !enabled
                ? null
                : (value) {
                    if (value != null) {
                      onReceiverChanged(config.withLanListener(source: value));
                    }
                  },
          ),
        ),
        if (Platform.isMacOS)
          NdButton(
            variant: NdButtonVariant.ghost,
            onPressed: enabled ? host.requestSystemPermissions : null,
            child: const Text('申请系统录屏与辅助功能权限'),
          ),
        _FolderSetting(
          key: ValueKey(('share', config.shareRoot)),
          initial: config.shareRoot,
          label: '被控端文件共享目录',
          enabled: enabled,
          onSave: (path) => onReceiverChanged(
            host.settingsDraft.withLanListener(shareRoot: path),
          ),
        ),
        const SizedBox(height: 12),
        _FolderSetting(
          key: ValueKey(('downloads', config.downloadRoot)),
          initial: config.downloadRoot,
          label: '本机文件接收目录',
          enabled: enabled,
          onSave: (path) => onReceiverChanged(
            host.settingsDraft.withLanListener(downloadRoot: path),
          ),
        ),
      ]),
      DesktopMaintenance(host: host),
    ];
  }

  Widget _themeSettings() {
    final blocked = appearanceSaving ?? saving;
    return _group('外观', '设置工作台与新打开的会话窗口的显示模式。', [
      _row(
        '明暗模式',
        '跟随系统会在系统外观改变时自动切换。',
        NdSegmented<ThemeMode>(
          key: const ValueKey('settings-theme-mode'),
          value: preferences.themeMode,
          options: const {
            ThemeMode.system: '跟随系统',
            ThemeMode.light: '亮色',
            ThemeMode.dark: '暗色',
          },
          onChanged: blocked
              ? null
              : (mode) {
                  if (mode != preferences.themeMode) {
                    (onAppearanceChanged ?? onSave)(
                      preferences.withThemeMode(mode),
                    );
                  }
                },
        ),
      ),
      const Text('界面使用 Inter 和 HarmonyOS Sans SC 字体。'),
    ]);
  }

  Future<void> _restore(BuildContext context) async {
    final choice = await NdModal.show<bool>(
      context,
      builder: (context) => NdModal(
        title: '恢复默认设置？',
        actions: [
          NdButton(
            variant: NdButtonVariant.ghost,
            onPressed: () => Navigator.pop(context),
            child: const Text('取消'),
          ),
          NdButton(
            variant: NdButtonVariant.primary,
            onPressed: () => Navigator.pop(context, true),
            child: const Text('恢复默认'),
          ),
        ],
        child: const Text('恢复工作台偏好。设备记录、密码和本机接入配置会保留。'),
      ),
    );
    if (choice == true) await onSave(const WorkspacePreferences());
  }

  Future<void> _record(BuildContext context, SessionShortcut action) async {
    final value = await NdModal.show<SessionHotkey>(
      context,
      builder: (context) => _RecordShortcut(
        action: action,
        unavailable: [
          for (final other in SessionShortcut.values)
            if (other != action) preferences.shortcut(other),
        ],
      ),
    );
    if (value != null) await onSave(preferences.withShortcut(action, value));
  }

  void _set(String field, Object value) =>
      onSave(preferences.withValue(field, value));

  Widget _toggle(
    String title,
    String description,
    String field, {
    bool fallback = false,
    String? tag,
    List<String>? selector,
  }) {
    final value = preferences.enabled(field, defaultValue: fallback);
    return _row(
      title,
      description,
      selector == null
          ? NdSwitch(
              value: value,
              label: title,
              onChanged: saving ? null : (value) => _set(field, value),
            )
          : NdSelect(
              width: 216,
              value: value,
              options: {false: selector[0], true: selector[1]},
              onChanged: saving
                  ? null
                  : (value) {
                      if (value != null) _set(field, value);
                    },
            ),
      tag: tag,
    );
  }

  Widget _select<T extends Object>(
    String title,
    String description,
    String field,
    T value,
    Map<T, String> labels,
  ) => _row(
    title,
    description,
    NdSelect<T>(
      width: 216,
      value: value,
      options: labels,
      onChanged: saving
          ? null
          : (value) {
              if (value != null) _set(field, value);
            },
    ),
  );

  Widget _phase(String name, String description) => _row(
    name,
    description,
    NdSwitch(value: false, label: '$name 阶段 2', onChanged: null),
    tag: '阶段 2',
  );

  Widget _slider(
    String name,
    String description,
    String field,
    int min,
    int max,
    int fallback, {
    String? tag,
  }) => _row(
    name,
    description,
    _PercentSlider(
      value: preferences.get<int>(field) ?? fallback,
      min: min,
      max: max,
      onChanged: saving ? null : (value) => _set(field, value),
    ),
    tag: tag,
  );

  Widget _group(String title, String description, List<Widget> rows) =>
      _SettingsGroup(title: title, description: description, rows: rows);
  Widget _row(
    String title,
    String description,
    Widget control, {
    String? tag,
  }) => _SettingRow(
    title: title,
    description: description,
    control: control,
    tag: tag,
  );
}
