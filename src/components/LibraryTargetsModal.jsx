import { Modal } from '@mantine/core';
import { memo, useCallback } from 'react';
import useBookmarkStore from '../store/store';
import { setLibraryTargets, syncBookmarks } from '../services/bookmarkServices';
import { TargetsForm } from './FolderTargetsModal';

const DESCRIPTION =
  'Chosen browser profiles get your whole library, every folder plus Unfiled, ' +
  'in a "Bookmark Store" folder on their bookmarks bar. Bookmarks a browser ' +
  'already has will show up there a second time. Close the browsers first: ' +
  'saving runs a sync, and an open browser is skipped until the next one.';

const LibraryTargetsModal = ({ opened, onClose }) => {
  const sources = useBookmarkStore((state) => state.sources);

  const handleSave = useCallback(async (sourceIds) => {
    const ok = await setLibraryTargets(sourceIds);
    if (ok) {
      syncBookmarks();
    }
    return ok;
  }, []);

  return (
    <Modal
      opened={opened}
      onClose={onClose}
      title='Send everything to browsers'
      radius='md'
      centered
    >
      {opened && (
        <TargetsForm
          initialSourceIds={sources
            .filter((source) => source.sendsLibrary)
            .map((source) => source.id)}
          description={DESCRIPTION}
          onSave={handleSave}
          onClose={onClose}
        />
      )}
    </Modal>
  );
};

export default memo(LibraryTargetsModal);
