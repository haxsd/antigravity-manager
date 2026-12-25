import React from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { Minus, Square, Copy, X } from 'lucide-react';
import { NavLogo } from './NavLogo';
import { NavMenu, TabId } from './NavMenu';
import { NavActions } from './NavActions';
import { LangCode } from '../../i18n/constants';
import { UpdateSnapshot } from '../../api';

interface NavbarProps {
  currentTab: TabId;
  onTabChange: (tab: TabId) => void;
  theme: 'light' | 'dark';
  onThemeToggle: (e: React.MouseEvent<HTMLButtonElement>) => void;
  lang: string;
  onLanguageChange: (lang: LangCode) => void;
  updateState?: UpdateSnapshot | null;
  onUpdatePillClick?: () => void;
  onCheckUpdate?: () => void;
}

function WindowControls({ lang }: { lang: string }) {
  const [maximized, setMaximized] = React.useState(false);
  const win = React.useMemo(() => getCurrentWindow(), []);
  React.useEffect(() => {
    let active = true;
    const refresh = async () => {
      const value = await win.isMaximized();
      if (active) setMaximized(value);
    };
    const sync = () => refresh().catch(error => console.warn('Window state unavailable', error));
    const listener = win.onResized(sync).catch(error => {
      console.warn('Window resize listener unavailable', error);
    });
    void sync();
    return () => { active = false; void listener.then(unlisten => unlisten?.()); };
  }, [win]);
  const zh = lang.startsWith('zh');
  const controls = [
    { title: zh ? '最小化' : 'Minimize', icon: Minus, run: () => win.minimize() },
    { title: maximized ? (zh ? '还原' : 'Restore') : (zh ? '最大化' : 'Maximize'), icon: maximized ? Copy : Square, run: () => win.toggleMaximize() },
    { title: zh ? '关闭' : 'Close', icon: X, run: () => win.close() },
  ];
  return <div className="flex shrink-0 border-l border-current/10 pl-1">
    {controls.map(({ title, icon: Icon, run }) => <button key={Icon.displayName} type="button" aria-label={title} title={title}
      className="grid h-9 w-9 place-items-center rounded hover:bg-black/10 dark:hover:bg-white/10 last:hover:bg-red-600 last:hover:text-white"
      onClick={() => void run().catch(error => console.warn(title, error))}><Icon size={14} /></button>)}
  </div>;
}

export const Navbar: React.FC<NavbarProps> = ({
  currentTab,
  onTabChange,
  theme,
  onThemeToggle,
  lang,
  onLanguageChange,
  updateState,
  onUpdatePillClick,
  onCheckUpdate,
}) => {
  const isMac =
    typeof navigator !== 'undefined' && /Mac/i.test(navigator.platform || navigator.userAgent);
  const windowsControls = isTauri() && /Windows/i.test(navigator.userAgent);

  return (
    <nav
      style={{ position: 'sticky', top: 0, zIndex: 50 }}
      className={`${isMac ? 'pt-7' : 'pt-2'} transition-colors duration-200 bg-[#F3F4F6]/95 dark:bg-[#09090b]/95 backdrop-blur-md border-b border-slate-200/60 dark:border-white/[0.06] select-none`}
      data-tauri-drag-region
    >
      <div className={`w-full mx-auto px-3 sm:px-4 relative ${windowsControls ? '' : 'max-w-[1400px]'}`} data-tauri-drag-region>
        {/* 单份响应式顶栏 DOM：避免重复挂载 WindowControls / 监听事件；桌面三段居中防撞，窄屏自然折为双行 */}
        <div
          className="flex flex-wrap md:flex-nowrap items-center justify-between gap-x-3 gap-y-1.5 py-1.5 md:py-0 md:h-12"
          data-tauri-drag-region
        >
          <div className="order-1 flex-1 min-w-0 overflow-hidden flex items-center" data-tauri-drag-region>
            <NavLogo />
          </div>

          <div
            className="order-3 md:order-2 w-full md:w-auto shrink-0 flex justify-center min-w-0 pb-0.5 md:pb-0"
            data-tauri-drag-region
          >
            <NavMenu currentTab={currentTab} onTabChange={onTabChange} lang={lang} />
          </div>

          <div
            className="order-2 md:order-3 md:flex-1 min-w-0 flex items-center justify-end gap-1.5 sm:gap-2 shrink-0"
            data-tauri-drag-region
          >
            <NavActions
              theme={theme}
              onThemeToggle={onThemeToggle}
              lang={lang}
              onLanguageChange={onLanguageChange}
              updateState={updateState}
              onUpdatePillClick={onUpdatePillClick}
              onCheckUpdate={onCheckUpdate}
            />
            {windowsControls && <WindowControls lang={lang} />}
          </div>
        </div>
      </div>
    </nav>
  );
};
