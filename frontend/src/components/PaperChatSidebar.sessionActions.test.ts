// The paper chat list must let people archive and delete conversations.
//
// No test runner is installed. Run with:
//     pnpm exec tsx src/components/PaperChatSidebar.sessionActions.test.ts
// Exits non-zero if any assertion fails.

import { readFileSync } from 'node:fs';

let failures = 0;
const check = (label: string, cond: boolean) => {
  if (cond) {
    // eslint-disable-next-line no-console
    console.log(`  ok  ${label}`);
  } else {
    failures += 1;
    // eslint-disable-next-line no-console
    console.error(`  FAIL ${label}`);
  }
};

const read = (path: string) => readFileSync(new URL(path, import.meta.url), 'utf8');
const sidebar = read('./PaperChatSidebar.tsx');
const menu = read('./SessionActionsMenu.tsx');

check('chat rows open a menu on right-click', sidebar.includes(`onClick={() => onSessionSelect(session.id)} onContextMenu={event => openSessionMenu(session, event)}`));
check('opening the menu suppresses the webview context menu', sidebar.includes('event.preventDefault();'));
check('each row has a visible "more" button for touchpad and keyboard users', sidebar.includes('className="paper-conversation-more" aria-haspopup="menu"'));
check('the "more" button sits beside the row, not nested inside it', /<\/button>\s*<button type="button" className="paper-conversation-more"/.test(sidebar));
check('the sidebar mounts the session actions menu', sidebar.includes('<SessionActionsMenu anchor={sessionMenu} onClose={closeSessionMenu} />'));

check('menu archives through the workspace context', menu.includes('await archiveSession(session.id)'));
check('menu pins and unpins', menu.includes('await pinSession(session.id, !session.pinnedAt)'));
check('menu renames', menu.includes('await renameSession(renaming.id, renameTitle)'));
check('delete only happens from the confirmation dialog', menu.includes('onClick={() => startDelete(session)}') && menu.includes('await deleteSession(deleting.id)') && !/onClick=\{\(\) => void deleteSession/.test(menu));
check('delete confirmation says it cannot be undone', menu.includes("'sidebar.deleteSessionConfirmDesc'") && menu.includes('cannot be undone'));
check('Enter does not confirm a permanent delete', !menu.includes('useConfirmationDialogKeyboard'));
check('Cancel is focused first in the delete dialog', /onClick=\{closeDelete\} disabled=\{deleteInFlight\} autoFocus/.test(menu));
check('menu labels come from existing locale keys', ['sidebar.renameSession', 'sidebar.pinSession', 'sidebar.unpinSession', 'sidebar.archiveSession', 'sidebar.deleteSession', 'sidebar.deleteSessionConfirmTitle'].every(key => menu.includes(`'${key}'`)));

const locales = ['en', 'zh', 'zh-TW', 'ja', 'ko', 'fr', 'es'];
for (const locale of locales) {
  const workspace = JSON.parse(read(`../locales/${locale}/workspace.json`)) as Record<string, string>;
  const common = JSON.parse(read(`../locales/${locale}/common.json`)) as Record<string, string>;
  const keys = ['sidebar.renameSession', 'sidebar.pinSession', 'sidebar.unpinSession', 'sidebar.archiveSession', 'sidebar.archivingSession', 'sidebar.deleteSession', 'sidebar.deleteSessionConfirmTitle', 'sidebar.deleteSessionConfirmDesc', 'sidebar.deletingSession', 'sidebar.sessionTitle', 'sidebar.saveSession'];
  check(`${locale} has every menu string`, keys.every(key => Boolean(workspace[key])) && Boolean(common.cancel));
}

if (failures > 0) {
  // eslint-disable-next-line no-console
  console.error(`\n${failures} check(s) failed`);
  process.exit(1);
}
