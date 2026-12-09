import { Modal } from '@mantine/core';
import { memo } from 'react';
import { setFolderTargets } from '../services/bookmarkServices';
import TargetsForm from './TargetsForm';

const FolderTargetsModal = ({ folder, onClose }) => (
  <Modal
    opened={folder != null}
    onClose={onClose}
    title={folder ? `Show "${folder.name}" in browsers` : ''}
    radius='md'
    centered
  >
    {folder && (
      <TargetsForm
        key={folder.id}
        initialSourceIds={folder.targets
          .filter((target) => target.state === 'active')
          .map((target) => target.sourceId)}
        description='Choose which browser profiles should receive this folder. Nothing is written to a browser until a later sync.'
        onSave={(sourceIds) => setFolderTargets(folder.id, sourceIds)}
        onClose={onClose}
      />
    )}
  </Modal>
);

export default memo(FolderTargetsModal);
