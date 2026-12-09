import { invoke } from '@tauri-apps/api/core';
import { notifications } from '@mantine/notifications';
import useBookmarkStore from '../store/store';

const refreshBookmarks = async () => {
  const bookmarks = await invoke('get_bookmarks');
  useBookmarkStore.getState().setBookmarks(bookmarks);
};

// Runs an action and reports a failure as a notification; returns whether it succeeded.
const runAction = async (title, action) => {
  try {
    await action();
  } catch (error) {
    notifications.show({ color: 'red', title, message: String(error) });
    return false;
  }
  return true;
};

export const addBookmark = async ({ name, link, description, folderId }) => {
  let result;
  try {
    result = await invoke('add_bookmark', {
      name,
      link,
      description,
      folderId,
    });
  } catch (error) {
    notifications.show({
      color: 'red',
      title: 'Could not add bookmark',
      message: String(error),
    });
    return null;
  }

  if (result.outcome === 'exists') {
    return result;
  }

  await refreshBookmarks();
  await loadFolders();

  const current = useBookmarkStore.getState();
  if (current.statusFilter === 'synced' || current.statusFilter === 'removed') {
    current.setStatusFilter('all');
  }

  const message =
    result.outcome === 'restored'
      ? `Restored “${result.name}”`
      : `Added to ${
          folderId == null
            ? 'Unfiled'
            : (current.folders.find((folder) => folder.id === folderId)?.name ??
              'a folder')
        }`;
  notifications.show({ color: 'green', message });

  return result;
};

export const openBookmark = (bookmark) =>
  runAction('Could not open link', () =>
    invoke('open_link', { link: bookmark.link })
  );

export const loadFolders = async () => {
  const folders = await invoke('list_folders');
  const store = useBookmarkStore.getState();
  store.setFolders(folders);

  const { selectedFolder } = store;
  if (
    typeof selectedFolder === 'number' &&
    !folders.some((folder) => folder.id === selectedFolder)
  ) {
    store.setSelectedFolder('all');
  }
};

// Shows the stored library at once, so a failed read is reported rather than left blank.
export const loadLibrary = async () => {
  try {
    await refreshBookmarks();
    await loadFolders();
  } catch (error) {
    notifications.show({
      color: 'red',
      title: 'Could not load your bookmarks',
      message: String(error),
    });
  }
};

export const createFolder = (name, parentId = null) =>
  runAction('Could not create folder', async () => {
    await invoke('create_folder', { name, parentId });
    await loadFolders();
  });

export const renameFolder = (folderId, name) =>
  runAction('Could not rename folder', async () => {
    await invoke('rename_folder', { folderId, name });
    await loadFolders();
  });

export const deleteFolder = (folderId) =>
  runAction('Could not delete folder', async () => {
    await invoke('delete_folder', { folderId });
    await refreshBookmarks();
    await loadFolders();
  });

export const setFolderTargets = (folderId, sourceIds) =>
  runAction('Could not update browsers for folder', async () => {
    await invoke('set_folder_targets', { folderId, sourceIds });
    await loadFolders();
    await loadSources();
  });

export const setLibraryTargets = (sourceIds) =>
  runAction('Could not update browsers for the library', async () => {
    await invoke('set_library_targets', { sourceIds });
    await loadSources();
  });

export const moveBookmark = (bookmarkId, folderId) =>
  runAction('Could not move bookmark', async () => {
    await invoke('move_bookmark', { bookmarkId, folderId });
    await refreshBookmarks();
    await loadFolders();
  });

export const loadSources = async () => {
  const sources = await invoke('list_sources');
  useBookmarkStore.getState().setSources(sources);
};

const notifySyncResult = (summary) => {
  if (summary.added > 0 || summary.markedRemoved > 0) {
    notifications.show({
      color: 'green',
      message: `Synced ${summary.sources} sources · ${summary.added} new · ${summary.markedRemoved} removed from browsers`,
    });
  }

  if (summary.failed.length > 0) {
    notifications.show({
      color: 'red',
      title: 'Some sources failed to sync',
      message: summary.failed.map((source) => source.label).join(', '),
    });
  }
};

const notifyWriteBack = (writeBack) => {
  if (!writeBack) {
    return;
  }

  const unique = (items) => [...new Set(items)];

  const updated = unique(writeBack.applied.map((source) => source.browser));
  if (updated.length > 0) {
    notifications.show({
      color: 'green',
      message: `Updated ${updated.join(', ')}`,
    });
  }

  const waiting = unique(
    writeBack.skipped
      .filter((source) => source.reason === 'browser_running')
      .map((source) => source.browser)
  );
  if (waiting.length > 0) {
    notifications.show({
      color: 'yellow',
      message: `Close ${waiting.join(', ')} to apply pending changes`,
    });
  }

  if (writeBack.failed.length > 0) {
    notifications.show({
      color: 'red',
      title: 'Could not write to some browsers',
      message: writeBack.failed
        .map((source) => `${source.label}: ${source.error}`)
        .join('\n'),
    });
  }
};

let inflight = null;

export const syncBookmarks = async () => {
  if (inflight) {
    return inflight;
  }

  const store = useBookmarkStore.getState();
  store.setSyncing(true);

  inflight = (async () => {
    try {
      const summary = await invoke('sync_bookmarks');
      await refreshBookmarks();
      await loadSources();
      await loadFolders();
      store.setLastSync({ ...summary, at: Date.now() });
      notifySyncResult(summary);
      notifyWriteBack(summary.writeBack);
      return summary;
    } catch (error) {
      notifications.show({
        color: 'red',
        title: 'Sync failed',
        message: String(error),
      });
      return null;
    } finally {
      store.setSyncing(false);
      inflight = null;
    }
  })();

  return inflight;
};

export const deleteBookmark = async (bookmark) => {
  await runAction('Could not delete bookmark', () =>
    invoke('delete_bookmark', { bookmarkId: bookmark.id })
  );
  await refreshBookmarks();
  await loadFolders();
};

export const restoreBookmark = async (bookmark) => {
  const restored = await runAction('Could not restore bookmark', () =>
    invoke('restore_bookmark', { bookmarkId: bookmark.id })
  );
  if (!restored) {
    return;
  }

  await refreshBookmarks();
  await loadFolders();
  notifications.show({
    color: 'green',
    message: `Restored “${bookmark.name}”`,
  });
};

export const purgeBookmark = async (bookmark) => {
  const purged = await runAction('Could not delete bookmark', () =>
    invoke('purge_bookmark', { bookmarkId: bookmark.id })
  );
  if (!purged) {
    return;
  }

  await refreshBookmarks();
  notifications.show({
    color: 'green',
    message: `Deleted “${bookmark.name}” permanently`,
  });
};

// Only the name and description can change here. Sync matches a browser's copy by its link, so
// a changed link would bring the old one back as a new bookmark on the next sync.
export const updateBookmark = async (bookmark, { name, description }) => {
  const saved = await runAction('Could not save bookmark', () =>
    invoke('update_bookmark', { bookmarkId: bookmark.id, name, description })
  );
  if (!saved) {
    return false;
  }

  await refreshBookmarks();
  notifications.show({ color: 'green', message: `Saved “${name}”` });
  return true;
};
