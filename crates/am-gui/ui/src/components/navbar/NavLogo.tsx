import React from 'react';

export const NavLogo: React.FC = () => {
  return (
    <div
      className="flex items-center gap-2 min-w-0 shrink-0 select-none"
      data-tauri-drag-region
      title="Antigravity Manager"
    >
      <img
        src="/logo.png"
        alt="Logo"
        className="w-7 h-7 rounded-lg shrink-0 pointer-events-none"
        draggable="false"
      />
      <span
        className="inline md:hidden lg:inline text-[13px] font-semibold text-gray-900 dark:text-zinc-100 whitespace-nowrap truncate tracking-tight pointer-events-none"
        data-tauri-drag-region
      >
        Antigravity Manager
      </span>
    </div>
  );
};
