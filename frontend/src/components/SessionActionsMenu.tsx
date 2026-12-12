import { useEffect, useRef, useState, type FormEvent } from 'react';
import { createPortal } from 'react-dom';
import { Archive, Eraser, LoaderCircle, Pencil, Pin, Trash2, X } from 'lucide-react';
import { useWorkspace } from '@/context/WorkspaceContext';
import { useAppScale } from '@/context/AppScaleContext';
import type { Session } from '@/types';

/** Where a conversation's action menu opens, in viewport pixels. */
export type SessionMenuAnchor = { session: Session; x: number; y: number };

const MENU_WIDTH = 180;
const MENU_HEIGHT = 204;

const itemClass =
  'flex w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 py-1.5 text-left text-[13px] text-[var(--ink-muted)] transition hover:bg-[var(--surface-1)] hover:text-[var(--ink)] focus-visible:bg-[var(--surface-1)] focus-visible:outline-none disabled:cursor-not-allowed disabled:opacity-50';
const dialogClass =
  'relative w-full max-w-md overflow-hidden rounded-xl border border-[var(--hairline-strong)] bg-[var(--canvas)]';

/**
 * Rename, pin, archive and delete for one conversation, opened from a list row.
 * The dialogs outlive the menu, so this stays mounted while `anchor` is null.
 */
export function SessionActionsMenu({ anchor, onClose }: { anchor: SessionMenuAnchor | null; onClose: () => void }) {
  const { t, renameSession, pinSession, archiveSession, deleteSession, clearSessionHistory } = useWorkspace();
  const appScale = useAppScale();
  const menuRef = useRef<HTMLDivElement | null>(null);
  const [busy, setBusy] = useState<'pin' | 'archive' | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<Session | null>(null);
  const [renameTitle, setRenameTitle] = useState('');
  const [renameError, setRenameError] = useState<string | null>(null);
  const [renameInFlight, setRenameInFlight] = useState(false);
  const [deleting, setDeleting] = useState<Session | null>(null);
  // The same confirmation serves both permanent actions: delete the chat, or clear its history.
  const [deleteKind, setDeleteKind] = useState<'delete' | 'clear'>('delete');
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const [deleteInFlight, setDeleteInFlight] = useState(false);

  const tr = (key: string, fallback: string, replacements?: Record<string, string | number>) => {
    const value = t(key, replacements);
    return value && value !== key ? value : fallback;
  };
  const errorText = (error: unknown, fallback: string) => (error instanceof Error ? error.message : fallback);

  const portalTarget = appScale.portalRoot ?? (typeof document === 'undefined' ? null : document.body);
  const scale = appScale.enabled && portalTarget === appScale.portalRoot ? appScale.scale : 1;

  // Close on a click elsewhere, Escape, scrolling or resizing; focus the first item for keyboard users.
  useEffect(() => {
    if (!anchor) return;
    setActionError(null);
    menuRef.current?.querySelector<HTMLButtonElement>('button:not(:disabled)')?.focus();
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Element | null;
      // The button that opened the menu toggles it itself.
      if (menuRef.current?.contains(target) || target?.closest?.('[aria-haspopup="menu"][aria-expanded="true"]')) return;
      onClose();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        onClose();
      }
    };
    const onViewportChange = () => onClose();
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown);
    window.addEventListener('resize', onViewportChange);
    window.addEventListener('scroll', onViewportChange, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('resize', onViewportChange);
      window.removeEventListener('scroll', onViewportChange, true);
    };
  }, [anchor, onClose]);

  const runMenuAction = async (kind: 'pin' | 'archive', session: Session) => {
    if (busy) return;
    setBusy(kind);
    setActionError(null);
    try {
      if (kind === 'pin') await pinSession(session.id, !session.pinnedAt);
      else await archiveSession(session.id);
      onClose();
    } catch (error) {
      setActionError(
        kind === 'pin'
          ? errorText(error, tr('sidebar.pinSessionFailed', 'Failed to update pin'))
          : errorText(error, tr('sidebar.archiveSessionFailed', 'Failed to archive session')),
      );
    } finally {
      setBusy(null);
    }
  };

  const startRename = (session: Session) => {
    setRenaming(session);
    setRenameTitle(session.title);
    setRenameError(null);
    onClose();
  };
  const closeRename = () => {
    if (renameInFlight) return;
    setRenaming(null);
    setRenameError(null);
  };
  const submitRename = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!renaming || renameInFlight || !renameTitle.trim()) return;
    setRenameInFlight(true);
    setRenameError(null);
    try {
      await renameSession(renaming.id, renameTitle);
      setRenaming(null);
    } catch (error) {
      setRenameError(errorText(error, tr('sidebar.renameSessionFailed', 'Failed to rename session')));
    } finally {
      setRenameInFlight(false);
    }
  };

  const startDelete = (session: Session, kind: 'delete' | 'clear' = 'delete') => {
    setDeleteKind(kind);
    setDeleting(session);
    setDeleteError(null);
    onClose();
  };
  const closeDelete = () => {
    if (deleteInFlight) return;
    setDeleting(null);
    setDeleteError(null);
  };
  const confirmDelete = async () => {
    if (!deleting || deleteInFlight) return;
    setDeleteInFlight(true);
    setDeleteError(null);
    try {
      if (deleteKind === 'clear') await clearSessionHistory(deleting.id);
      else await deleteSession(deleting.id);
      setDeleting(null);
    } catch (error) {
      setDeleteError(deleteKind === 'clear'
        ? errorText(error, tr('sidebar.clearHistoryFailed', 'Failed to clear the history'))
        : errorText(error, tr('sidebar.deleteSessionFailed', 'Failed to delete session')));
    } finally {
      setDeleteInFlight(false);
    }
  };

  // Escape cancels; deleting is permanent, so Enter only acts on the focused button (Cancel by default).
  useEffect(() => {
    if (!deleting || deleteInFlight) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      setDeleting(null);
      setDeleteError(null);
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [deleting, deleteInFlight]);

  if (!portalTarget) return null;

  const menu = anchor && (() => {
    const viewportWidth = window.innerWidth / scale;
    const viewportHeight = window.innerHeight / scale;
    const left = Math.min(Math.max(8, anchor.x / scale), Math.max(8, viewportWidth - MENU_WIDTH - 8));
    const top = Math.min(Math.max(8, anchor.y / scale), Math.max(8, viewportHeight - MENU_HEIGHT - 8));
    const session = anchor.session;
    return (
      <div
        ref={menuRef}
        role="menu"
        aria-label={session.title}
        data-session-actions-menu
        className="fixed z-[1001] w-[180px] overflow-hidden rounded-xl border border-[var(--hairline-strong)] bg-[var(--surface-3)] p-1 shadow-lg"
        style={{ left, top }}
        onContextMenu={event => event.preventDefault()}
      >
        <button type="button" role="menuitem" className={itemClass} disabled={Boolean(busy)} onClick={() => startRename(session)}>
          <Pencil className="h-3.5 w-3.5 shrink-0 text-[var(--ink-tertiary)]" />
          {tr('sidebar.renameSession', 'Rename')}
        </button>
        <button type="button" role="menuitem" className={itemClass} disabled={Boolean(busy)} onClick={() => void runMenuAction('pin', session)}>
          {busy === 'pin' ? <LoaderCircle className="h-3.5 w-3.5 shrink-0 animate-spin text-[var(--primary)]" /> : <Pin className="h-3.5 w-3.5 shrink-0 text-[var(--ink-tertiary)]" />}
          {busy === 'pin'
            ? tr('sidebar.updatingPin', 'Updating...')
            : session.pinnedAt
              ? tr('sidebar.unpinSession', 'Unpin')
              : tr('sidebar.pinSession', 'Pin to top')}
        </button>
        <button type="button" role="menuitem" className={itemClass} disabled={Boolean(busy)} onClick={() => void runMenuAction('archive', session)}>
          {busy === 'archive' ? <LoaderCircle className="h-3.5 w-3.5 shrink-0 animate-spin text-[var(--primary)]" /> : <Archive className="h-3.5 w-3.5 shrink-0 text-[var(--ink-tertiary)]" />}
          {busy === 'archive' ? tr('sidebar.archivingSession', 'Archiving...') : tr('sidebar.archiveSession', 'Archive')}
        </button>
        <div className="my-1 border-t border-[var(--hairline)]" />
        <button
          type="button"
          role="menuitem"
          className={`${itemClass} !text-red-500 hover:!bg-red-500/10`}
          disabled={Boolean(busy)}
          onClick={() => startDelete(session, 'clear')}
        >
          <Eraser className="h-3.5 w-3.5 shrink-0" />
          {tr('sidebar.clearHistory', 'Clear history')}
        </button>
        <button
          type="button"
          role="menuitem"
          className={`${itemClass} !text-red-500 hover:!bg-red-500/10`}
          disabled={Boolean(busy)}
          onClick={() => startDelete(session)}
        >
          <Trash2 className="h-3.5 w-3.5 shrink-0" />
          {tr('sidebar.deleteSession', 'Delete')}
        </button>
        {actionError && <p className="px-2.5 py-1 text-[11px] leading-snug text-red-500">{actionError}</p>}
      </div>
    );
  })();

  return createPortal(
    <>
      {menu}
      {renaming && (
        <div className="fixed inset-0 z-[1002] flex items-center justify-center p-4" role="presentation">
          <div className="absolute inset-0 bg-black/40" onClick={closeRename} />
          <section role="dialog" aria-modal="true" aria-labelledby="paper-rename-session-title" className={dialogClass}>
            <header className="flex items-center justify-between border-b border-[var(--hairline)] px-5 py-4">
              <h2 id="paper-rename-session-title" className="text-[14px] font-semibold text-[var(--ink)]">{tr('sidebar.renameSession', 'Rename session')}</h2>
              <button type="button" aria-label={tr('cancel', 'Cancel')} className="rounded-md p-1 text-[var(--ink-tertiary)] hover:bg-[var(--surface-3)]" onClick={closeRename} disabled={renameInFlight}>
                <X className="h-4 w-4" />
              </button>
            </header>
            <form className="space-y-4 p-5" onSubmit={submitRename} onKeyDown={event => { if (event.key === 'Escape') closeRename(); }}>
              <label className="block">
                <span className="mb-1.5 block text-[13px] font-medium text-[var(--ink-tertiary)]">{tr('sidebar.sessionTitle', 'Session title')}</span>
                <input
                  className="w-full rounded-md border border-[var(--hairline)] bg-[var(--surface-1)] px-3 py-2 text-[14px] text-[var(--ink)] outline-none focus:border-[var(--primary)]"
                  value={renameTitle}
                  onChange={event => setRenameTitle(event.target.value)}
                  disabled={renameInFlight}
                  autoFocus
                />
              </label>
              {renameError && <p className="text-[13px] text-red-500">{renameError}</p>}
              <div className="flex justify-end gap-2">
                <button type="button" className="rounded-md border border-[var(--hairline-strong)] px-3 py-1.5 text-xs font-medium text-[var(--ink-muted)]" onClick={closeRename} disabled={renameInFlight}>{tr('cancel', 'Cancel')}</button>
                <button type="submit" className="rounded-md bg-[var(--ink)] px-3 py-1.5 text-xs font-medium text-[var(--canvas)] disabled:opacity-50" disabled={renameInFlight || !renameTitle.trim()}>{tr('sidebar.saveSession', 'Save')}</button>
              </div>
            </form>
          </section>
        </div>
      )}
      {deleting && (
        <div className="fixed inset-0 z-[1002] flex items-center justify-center p-4" role="presentation">
          <div className="absolute inset-0 bg-black/40" onClick={closeDelete} />
          <section role="alertdialog" aria-modal="true" aria-labelledby="paper-delete-session-title" aria-describedby="paper-delete-session-desc" className={dialogClass}>
            <div className="space-y-3 p-5">
              <h2 id="paper-delete-session-title" className="text-[14px] font-semibold text-[var(--ink)]">{deleteKind === 'clear' ? tr('sidebar.clearHistoryConfirmTitle', 'Clear the history?') : tr('sidebar.deleteSessionConfirmTitle', 'Delete session?')}</h2>
              <p id="paper-delete-session-desc" className="text-[13px] leading-relaxed text-[var(--ink-muted)]">
                {deleteKind === 'clear'
                  ? tr('sidebar.clearHistoryConfirmDesc', `Every message in "${deleting.title}" is permanently deleted, along with run logs, shared records, attachments and the members' context. The chat, its members and settings stay. This cannot be undone.`, { name: deleting.title })
                  : tr('sidebar.deleteSessionConfirmDesc', `"${deleting.title}" will be permanently deleted. This action cannot be undone.`, { name: deleting.title })}
              </p>
              {deleteError && <p className="text-[13px] text-red-500">{deleteError}</p>}
              <div className="flex justify-end gap-2 pt-2">
                <button type="button" className="rounded-md border border-[var(--hairline-strong)] px-3 py-1.5 text-xs font-medium text-[var(--ink-muted)]" onClick={closeDelete} disabled={deleteInFlight} autoFocus>{tr('cancel', 'Cancel')}</button>
                <button type="button" className="rounded-md bg-red-600 px-3 py-1.5 text-xs font-medium text-white disabled:opacity-50" onClick={() => void confirmDelete()} disabled={deleteInFlight}>
                  {deleteKind === 'clear'
                    ? (deleteInFlight ? tr('sidebar.clearingHistory', 'Clearing...') : tr('sidebar.clearHistory', 'Clear history'))
                    : (deleteInFlight ? tr('sidebar.deletingSession', 'Deleting...') : tr('sidebar.deleteSession', 'Delete'))}
                </button>
              </div>
            </div>
          </section>
        </div>
      )}
    </>,
    portalTarget,
  );
}
