import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../assist/connection_mode_menu.dart';
import '../connection/desktop_settings.dart';
import '../connection/session_permissions.dart';
import '../lan/host_controller.dart';
import '../lan/native_collaboration.dart';
import '../ui/workspace_widgets.dart';
import 'workspace_preferences.dart';

part 'settings_controls.dart';
part 'settings_editors.dart';

enum SettingsCategory {
  display('显示与连接', Icons.desktop_windows_outlined),
  input('键盘与鼠标', Icons.tune_outlined),
  shortcuts('快捷键', Icons.keyboard_outlined),
  security('安全设置', Icons.key_outlined),
  network('网络设置', Icons.lan_outlined);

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
    required this.onAdvanced,
    required this.onResetPresets,
    required this.onSaveProxy,
    required this.onTemporaryPassword,
  });

  final SettingsCategory category;
  final ValueChanged<SettingsCategory> onCategory;
  final WorkspacePreferences preferences;
  final HostController? host;
  final bool saving;
  final Future<void> Function(WorkspacePreferences) onSave;
  final Future<void> Function(DesktopSettings) onReceiverChanged;
  final VoidCallback onAdvanced, onResetPresets, onTemporaryPassword;
  final Future<bool> Function(Map<String, Object?>, String?) onSaveProxy;

  @override
  Widget build(BuildContext context) => WorkspacePage(
    title: '设置',
    subtitle: '管理远控预设、显示与性能、键鼠快捷键、安全验证和网络',
    actions: OutlinedButton.icon(
      onPressed: saving ? null : () => _restore(context),
      icon: const Icon(Icons.refresh, size: 16),
      label: const Text('恢复默认设置'),
    ),
    scroll: false,
    child: LayoutBuilder(
      builder: (context, size) {
        final compact = size.maxWidth < 532;
        final menu = WorkspaceCard(
          padding: const EdgeInsets.all(8),
          child: compact
              ? Wrap(spacing: 5, runSpacing: 4, children: _categories(context))
              : Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: _categories(context),
                ),
        );
        final main = SingleChildScrollView(
          key: PageStorageKey(category),
          padding: const EdgeInsets.only(bottom: 26),
          child: Align(
            alignment: Alignment.topLeft,
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 820),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: _groups(context),
              ),
            ),
          ),
        );
        return compact
            ? Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  menu,
                  const SizedBox(height: 14),
                  Expanded(child: main),
                ],
              )
            : Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  SizedBox(width: 172, child: menu),
                  const SizedBox(width: 22),
                  Expanded(child: main),
                ],
              );
      },
    ),
  );

  List<Widget> _categories(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return [
      for (final item in SettingsCategory.values)
        Padding(
          padding: const EdgeInsets.only(bottom: 3),
          child: Semantics(
            selected: item == category,
            child: TextButton(
              style: TextButton.styleFrom(
                backgroundColor: item == category
                    ? colors.primaryContainer
                    : null,
                foregroundColor: item == category
                    ? colors.primary
                    : colors.onSurfaceVariant,
                minimumSize: const Size(0, 36),
                padding: const EdgeInsets.symmetric(horizontal: 12),
                tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                alignment: Alignment.centerLeft,
              ),
              onPressed: () => onCategory(item),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Icon(item.icon, size: 16),
                  const SizedBox(width: 9),
                  Text(item.label),
                  if (item == category) const SizedBox(width: 5),
                ],
              ),
            ),
          ),
        ),
    ];
  }

  List<Widget> _groups(BuildContext context) {
    final host = this.host;
    final config = host?.settings;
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
    return switch (category) {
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
                TextButton(
                  onPressed: saving ? null : onResetPresets,
                  child: const Text('还原配置'),
                ),
                WarmSwitch(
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
          _phase('真彩模式（YUV 4:4:4）', '为彩色小字和边缘保留完整的色度采样。'),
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
          _row(
            '硬编优先',
            '仅在本机作为被控端时，优先使用可用的硬件编码器。',
            WarmSwitch(
              value: config?.softwareEncoding != true,
              label: '硬编优先',
              onChanged: !canApply
                  ? null
                  : (value) => onReceiverChanged(
                      config.withLanListener(softwareEncoding: !value),
                    ),
            ),
          ),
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
      ],
      SettingsCategory.shortcuts => [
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
              OutlinedButton(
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
            OutlinedButton(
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
            '决定通过密码验证后由谁批准会话。',
            _PreferenceSelect<ApprovalPolicy>(
              value: config?.approvalPolicy ?? ApprovalPolicy.manual,
              options: {
                for (final item in ApprovalPolicy.values) item: item.label,
              },
              onChanged: !canApply
                  ? null
                  : (value) {
                      if (value != null) {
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
            WarmSwitch(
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
            WarmSwitch(
              value: config?.allowShell == true,
              label: '允许远程终端（PTY）',
              onChanged: !canApply || trustedOnly
                  ? null
                  : (value) => onReceiverChanged(
                      config.withLanListener(allowShell: value),
                    ),
            ),
          ),
          _row(
            '权限、共享与维护',
            '管理可信设备、共享目录、系统权限和托盘。',
            OutlinedButton(
              onPressed: canApply ? onAdvanced : null,
              child: const Text('打开接入设置'),
            ),
          ),
        ]),
      ],
      SettingsCategory.network => [
        _group('网络代理设置', '代理密码保存在系统凭据库。', [
          _ProxySettings(
            key: ValueKey(preferences.get<Map>('proxy')),
            initial:
                preferences.get<Map>('proxy')?.cast<String, Object?>() ??
                const {},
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
            WarmSwitch(
              value: config?.lanDiscoveryDisabled != true,
              label: '局域网自动发现',
              onChanged: !canApply
                  ? null
                  : (value) => onReceiverChanged(
                      config.withLanListener(lanDiscoveryDisabled: !value),
                    ),
            ),
          ),
          _row(
            'ID 服务与局域网',
            '可编辑自托管服务、监听网卡、端口及强制中继。',
            OutlinedButton(
              onPressed: canApply ? onAdvanced : null,
              child: const Text('编辑连接服务'),
            ),
          ),
        ]),
      ],
    };
  }

  Future<void> _restore(BuildContext context) async {
    final choice = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('恢复默认设置？'),
        content: const Text('恢复工作台偏好。设备记录、密码和本机接入配置会保留。'),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: const Text('取消'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('恢复默认'),
          ),
        ],
      ),
    );
    if (choice == true) await onSave(const WorkspacePreferences());
  }

  Future<void> _record(BuildContext context, SessionShortcut action) async {
    final value = await showDialog<SessionHotkey>(
      context: context,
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
          ? WarmSwitch(
              value: value,
              label: title,
              onChanged: saving ? null : (value) => _set(field, value),
            )
          : _PreferenceSelect(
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
    _PreferenceSelect<T>(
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
    WarmSwitch(value: false, label: '$name 阶段 2', onChanged: null),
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
