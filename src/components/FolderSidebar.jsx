import {
  ActionIcon,
  Badge,
  Box,
  Button,
  Group,
  Menu,
  NavLink,
  ScrollArea,
  Stack,
  Text,
} from '@mantine/core';
import { useDisclosure } from '@mantine/hooks';
import { modals } from '@mantine/modals';
import { memo, useCallback, useEffect, useMemo, useState } from 'react';
import useBookmarkStore from '../store/store';
import {
  buildFolderTree,
  isDeleted,
  subtreeCounts,
} from '../helpers/helpers';
import {
  createFolder,
  deleteFolder,
  renameFolder,
} from '../services/bookmarkServices';
import FolderNameModal from './FolderNameModal';
import FolderTargetsModal from './FolderTargetsModal';
import LibraryTargetsModal from './LibraryTargetsModal';

const confirmDeleteFolder = (folder) => {
  modals.openConfirmModal({
    title: 'Delete folder',
    centered: true,
    children: (
      <Text size='sm'>
        Delete &quot;{folder.name}&quot;? Its bookmarks move to Unfiled, and any
        subfolders are deleted too. Folders in your browsers are not touched,
        and sync won&apos;t bring this one back.
      </Text>
    ),
    labels: { confirm: 'Delete', cancel: 'Cancel' },
    confirmProps: { color: 'red' },
    onConfirm: () => deleteFolder(folder.id),
  });
};

const publishedTo = (folder, browsersBySource) => {
  const browsers = [
    ...new Set(
      folder.targets
        .filter((target) => target.state === 'active')
        .map((target) => browsersBySource.get(target.sourceId))
        .filter(Boolean)
    ),
  ];
  return browsers.length > 0 ? `In: ${browsers.join(', ')}` : undefined;
};

const FolderNode = ({
  folder,
  selectedFolder,
  openFolders,
  counts,
  onSelect,
  onToggle,
  onRename,
  onAddChild,
  onPublish,
  browsersBySource,
}) => {
  const hasChildren = folder.children.length > 0;
  const isOpen = openFolders.includes(folder.id);

  // The chevron, the name and the menu are separate buttons side by side. A button cannot hold
  // another button, and each of them has to be reachable from the keyboard.
  return (
    <Box>
      <Group
        gap={4}
        wrap='nowrap'
        align='center'
      >
        {hasChildren ? (
          <ActionIcon
            variant='subtle'
            color='gray'
            size='sm'
            aria-label={`${isOpen ? 'Collapse' : 'Expand'} ${folder.name}`}
            aria-expanded={isOpen}
            onClick={() => onToggle(folder.id)}
          >
            <span
              style={{
                display: 'inline-block',
                transform: isOpen ? 'rotate(90deg)' : undefined,
                transition: 'transform 150ms ease',
              }}
            >
              ▸
            </span>
          </ActionIcon>
        ) : (
          <Box w={26} />
        )}

        <NavLink
          label={<span title={folder.name}>{folder.name}</span>}
          description={publishedTo(folder, browsersBySource)}
          active={selectedFolder === folder.id}
          noWrap
          onClick={() => onSelect(folder.id)}
          style={{ flex: 1, minWidth: 0 }}
          styles={{ section: { flexShrink: 0 } }}
          rightSection={
            <Badge
              variant='light'
              color='gray'
            >
              {counts.get(folder.id) ?? folder.bookmarkCount}
            </Badge>
          }
        />

        <Menu
          position='bottom-end'
          withinPortal
        >
          <Menu.Target>
            <ActionIcon
              variant='subtle'
              color='gray'
              size='sm'
              aria-label={`Actions for ${folder.name}`}
            >
              ⋯
            </ActionIcon>
          </Menu.Target>
          <Menu.Dropdown>
            <Menu.Item onClick={() => onRename(folder)}>Rename</Menu.Item>
            {folder.parentId == null && (
              <Menu.Item onClick={() => onPublish(folder)}>
                Show in browsers…
              </Menu.Item>
            )}
            <Menu.Item onClick={() => onAddChild(folder)}>
              New subfolder
            </Menu.Item>
            <Menu.Item
              color='red'
              onClick={() => confirmDeleteFolder(folder)}
            >
              Delete
            </Menu.Item>
          </Menu.Dropdown>
        </Menu>
      </Group>

      {hasChildren && isOpen && (
        <Box pl={12}>
          {folder.children.map((child) => (
            <FolderNode
              key={child.id}
              folder={child}
              selectedFolder={selectedFolder}
              openFolders={openFolders}
              counts={counts}
              onSelect={onSelect}
              onToggle={onToggle}
              onRename={onRename}
              onAddChild={onAddChild}
              onPublish={onPublish}
              browsersBySource={browsersBySource}
            />
          ))}
        </Box>
      )}
    </Box>
  );
};

const FolderSidebar = () => {
  const folders = useBookmarkStore((state) => state.folders);
  const bookmarks = useBookmarkStore((state) => state.bookmarks);
  const selectedFolder = useBookmarkStore((state) => state.selectedFolder);
  const setSelectedFolder = useBookmarkStore(
    (state) => state.setSelectedFolder
  );
  const openFolders = useBookmarkStore((state) => state.openFolders);
  const toggleFolder = useBookmarkStore((state) => state.toggleFolder);
  const openFolder = useBookmarkStore((state) => state.openFolder);

  // { mode: 'create' | 'rename', parentId?, folder? } or null when closed
  const [editing, setEditing] = useState(null);

  const tree = useMemo(() => buildFolderTree(folders), [folders]);
  const counts = useMemo(() => subtreeCounts(folders), [folders]);
  const liveBookmarks = useMemo(
    () => bookmarks.filter((bookmark) => !isDeleted(bookmark)),
    [bookmarks]
  );
  const unfiledCount = useMemo(
    () => liveBookmarks.filter((bookmark) => bookmark.folderId == null).length,
    [liveBookmarks]
  );

  const sources = useBookmarkStore((state) => state.sources);
  const [publishing, setPublishing] = useState(null);
  const [libraryOpened, { open: openLibrary, close: closeLibrary }] =
    useDisclosure(false);

  const browsersBySource = useMemo(
    () => new Map(sources.map((source) => [source.id, source.browser])),
    [sources]
  );
  // re-derived from the store so the modal sees fresh targets after a save
  const publishingFolder = useMemo(
    () => folders.find((folder) => folder.id === publishing) ?? null,
    [folders, publishing]
  );

  // Opens every ancestor of a newly selected folder, so it is never hidden in a closed branch.
  useEffect(() => {
    if (typeof selectedFolder !== 'number') {
      return;
    }
    const { folders: current } = useBookmarkStore.getState();
    let parentId = current.find((folder) => folder.id === selectedFolder)
      ?.parentId;
    while (parentId != null) {
      openFolder(parentId);
      parentId = current.find((folder) => folder.id === parentId)?.parentId;
    }
  }, [selectedFolder, openFolder]);

  const closeModal = useCallback(() => setEditing(null), []);
  const openCreate = useCallback(
    (parent) => setEditing({ mode: 'create', parentId: parent?.id ?? null }),
    []
  );
  const openRename = useCallback(
    (folder) => setEditing({ mode: 'rename', folder }),
    []
  );

  const handleSubmit = useCallback(
    async (name) => {
      const current = editing;
      setEditing(null);
      if (current.mode === 'create') {
        await createFolder(name, current.parentId);
      } else {
        await renameFolder(current.folder.id, name);
      }
    },
    [editing]
  );

  const modalTitle =
    editing?.mode === 'rename'
      ? 'Rename folder'
      : editing?.parentId != null
        ? 'New subfolder'
        : 'New folder';

  return (
    <Stack
      gap='xs'
      h='100%'
    >
      <Button
        variant='light'
        onClick={() => openCreate(null)}
      >
        New folder
      </Button>
      <Button
        variant='subtle'
        onClick={openLibrary}
      >
        Send everything to browsers…
      </Button>

      <ScrollArea
        type='auto'
        style={{ flex: 1, minHeight: 0 }}
      >
        <div>
          <NavLink
            label='All bookmarks'
            active={selectedFolder === 'all'}
            onClick={() => setSelectedFolder('all')}
            rightSection={
              <Badge
                variant='light'
                color='gray'
              >
                {liveBookmarks.length}
              </Badge>
            }
          />
          <NavLink
            label='Unfiled'
            active={selectedFolder === 'unfiled'}
            onClick={() => setSelectedFolder('unfiled')}
            rightSection={
              <Badge
                variant='light'
                color='gray'
              >
                {unfiledCount}
              </Badge>
            }
          />
          {tree.map((folder) => (
            <FolderNode
              key={folder.id}
              folder={folder}
              selectedFolder={selectedFolder}
              openFolders={openFolders}
              counts={counts}
              onSelect={setSelectedFolder}
              onToggle={toggleFolder}
              onRename={openRename}
              onAddChild={openCreate}
              onPublish={(target) => setPublishing(target.id)}
              browsersBySource={browsersBySource}
            />
          ))}
        </div>
      </ScrollArea>

      <FolderTargetsModal
        folder={publishingFolder}
        onClose={() => setPublishing(null)}
      />

      <LibraryTargetsModal
        opened={libraryOpened}
        onClose={closeLibrary}
      />

      <FolderNameModal
        opened={editing !== null}
        onClose={closeModal}
        title={modalTitle}
        initialName={editing?.mode === 'rename' ? editing.folder.name : ''}
        onSubmit={handleSubmit}
      />
    </Stack>
  );
};

export default memo(FolderSidebar);
