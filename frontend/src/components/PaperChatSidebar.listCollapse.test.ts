import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

// The conversation list folds to the rail; "Me" folds it when it already
// shows the chats and brings it back otherwise; members and the workspace
// open it again. The choice survives a restart.
const sidebar = readFileSync(new URL('./PaperChatSidebar.tsx', import.meta.url), 'utf8');
assert.ok(sidebar.includes("const LIST_COLLAPSED_KEY = 'onebrain-paper-list-collapsed';"));
assert.ok(sidebar.includes('data-list-collapsed={listCollapsed || undefined}'));
assert.ok(sidebar.includes('if (chatsShown && !listCollapsed) setListCollapsed(true); else showChats();'));
assert.ok(sidebar.includes('aria-expanded={!listCollapsed}'));
assert.match(sidebar, /const showChats = \(\) => \{ setListCollapsed\(false\);/);
assert.match(sidebar, /const showMember = \(id: string\) => \{ setListCollapsed\(false\);/);
assert.ok(sidebar.includes('className="paper-icon-button paper-list-collapse"'));
// The workspace button opens a folded list on the workspace, not back on chats.
assert.ok(sidebar.includes('if (listCollapsed) { setListCollapsed(false); setShowWorkspace(true); } else setShowWorkspace(value => !value);'));

// Only the desktop sidebar narrows to the rail; the drawer keeps its list.
const css = readFileSync(new URL('../styles/ui-chat.css', import.meta.url), 'utf8');
assert.ok(css.includes('.paper-app-shell > aside:has(.paper-navigation[data-list-collapsed]) { width: 85px !important; }'));
assert.ok(css.includes('.paper-app-shell > aside .paper-navigation[data-list-collapsed] .paper-conversation-panel { display: none; }'));
const narrow = css.slice(css.indexOf('@media (max-width: 1000px)'));
assert.ok(
  narrow.indexOf('width: 85px') > narrow.indexOf('width: 324px'),
  'the folded width wins over the narrow-window width',
);

console.log('PaperChatSidebar list collapse: PASS');
