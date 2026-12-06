import { desktop, isMacOS } from './lib';

/** App-wide commands that can be triggered from the native menu bar. */
export type AppCommand =
  | 'new-trade'
  | 'search'
  | 'settings'
  | 'import'
  | 'refresh'
  | 'market'
  | 'toggle-sidebar';

let installed = false;
let appMenu: { setAsAppMenu(): Promise<unknown> } | null = null;

/**
 * Installs the macOS menu bar. Other platforms keep the native window chrome
 * and the in-app sidebar entry for Settings (a Win32 menu bar would undo the
 * compact look), while the same commands stay available as Ctrl shortcuts.
 *
 * Safe to call from a React effect in StrictMode: the second call is a no-op.
 */
export async function installAppMenu(onCommand: (command: AppCommand) => void): Promise<void> {
  if (!desktop || !isMacOS || installed) return;
  installed = true;
  try {
    const { Menu } = await import('@tauri-apps/api/menu');
    const command = (id: AppCommand, text: string, accelerator?: string) => ({
      id,
      text,
      accelerator,
      action: () => onCommand(id),
    });
    const separator = { item: 'Separator' as const };

    const menu = await Menu.new({
      items: [
        {
          text: 'Wheel Tracker',
          items: [
            { item: { About: null }, text: '关于 Wheel Tracker' },
            separator,
            command('settings', '设置…', 'CmdOrCtrl+Comma'),
            separator,
            { item: 'Hide' as const, text: '隐藏 Wheel Tracker' },
            { item: 'HideOthers' as const, text: '隐藏其他' },
            { item: 'ShowAll' as const, text: '全部显示' },
            separator,
            { item: 'Quit' as const, text: '退出 Wheel Tracker' },
          ],
        },
        {
          text: '文件',
          items: [
            command('new-trade', '记一笔', 'CmdOrCtrl+N'),
            command('import', '导入…', 'CmdOrCtrl+Shift+I'),
            separator,
            { item: 'CloseWindow' as const, text: '关闭窗口' },
          ],
        },
        {
          text: '编辑',
          items: [
            { item: 'Undo' as const, text: '撤销' },
            { item: 'Redo' as const, text: '重做' },
            separator,
            { item: 'Cut' as const, text: '剪切' },
            { item: 'Copy' as const, text: '拷贝' },
            { item: 'Paste' as const, text: '粘贴' },
            { item: 'SelectAll' as const, text: '全选' },
          ],
        },
        {
          text: '显示',
          items: [
            command('search', '全局搜索', 'CmdOrCtrl+K'),
            command('market', '行情'),
            command('refresh', '刷新账本', 'CmdOrCtrl+R'),
            separator,
            command('toggle-sidebar', '显示/隐藏侧边栏', 'Control+Command+S'),
            separator,
            { item: 'Fullscreen' as const, text: '进入全屏幕' },
          ],
        },
        {
          text: '窗口',
          items: [
            { item: 'Minimize' as const, text: '最小化' },
            { item: 'Maximize' as const, text: '缩放' },
            separator,
            { item: 'BringAllToFront' as const, text: '前置全部窗口' },
          ],
        },
      ],
    });
    appMenu = menu;
    await menu.setAsAppMenu();
  } catch (failure) {
    installed = false;
    appMenu = null;
    console.warn('应用菜单初始化失败', failure);
  }
}
