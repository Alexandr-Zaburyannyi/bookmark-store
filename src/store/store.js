import { create } from 'zustand';
import { persist } from 'zustand/middleware';

const useBookmarkStore = create(
  persist(
    (set) => ({
      bookmarks: [],
      setBookmarks: (bookmarks) => set(() => ({ bookmarks })),

      sources: [],
      setSources: (sources) => set(() => ({ sources })),

      syncing: false,
      setSyncing: (syncing) => set(() => ({ syncing })),

      lastSync: null,
      setLastSync: (lastSync) => set(() => ({ lastSync })),

      folders: [],
      setFolders: (folders) => set(() => ({ folders })),

      selectedFolder: 'all',
      setSelectedFolder: (selectedFolder) => set(() => ({ selectedFolder })),

      openFolders: [],
      toggleFolder: (folderId) =>
        set((state) => ({
          openFolders: state.openFolders.includes(folderId)
            ? state.openFolders.filter((id) => id !== folderId)
            : [...state.openFolders, folderId],
        })),
      openFolder: (folderId) =>
        set((state) =>
          state.openFolders.includes(folderId)
            ? state
            : { openFolders: [...state.openFolders, folderId] }
        ),

      statusFilter: 'all',
      setStatusFilter: (statusFilter) => set(() => ({ statusFilter })),

      searchQuery: '',
      setSearchQuery: (searchQuery) => set(() => ({ searchQuery })),
    }),
    {
      name: 'bookmark-store-ui',
      partialize: (state) => ({ openFolders: state.openFolders }),
      // Only the ids are kept; anything else in storage is ignored.
      merge: (persisted, current) => ({
        ...current,
        openFolders: [persisted?.openFolders ?? []].flat().filter(Number.isInteger),
      }),
    }
  )
);

export default useBookmarkStore;
