import { Button, Checkbox, Modal, Stack, Text, Tooltip } from '@mantine/core';
import { memo, useEffect, useState } from 'react';
import useBookmarkStore from '../store/store';
import { loadSources, setFolderTargets } from '../services/bookmarkServices';

export const TargetsForm = ({
  initialSourceIds,
  description,
  onSave,
  onClose,
}) => {
  const sources = useBookmarkStore((state) => state.sources);
  const [selected, setSelected] = useState(() => initialSourceIds.map(String));
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    loadSources();
  }, []);

  const handleSave = async () => {
    setSaving(true);
    const ok = await onSave(selected.map(Number));
    setSaving(false);
    if (ok) {
      onClose();
    }
  };

  return (
    <Stack>
      <Text
        size='sm'
        c='dimmed'
      >
        {description}
      </Text>
      <Checkbox.Group
        value={selected}
        onChange={setSelected}
      >
        <Stack gap='xs'>
          {sources.map((source) => (
            <Tooltip
              key={source.id}
              label='This profile uses encrypted bookmark storage'
              disabled={source.writability !== 'encrypted'}
            >
              <div>
                <Checkbox
                  value={String(source.id)}
                  label={`${source.browser} · ${source.profile}`}
                  disabled={source.writability === 'encrypted'}
                />
              </div>
            </Tooltip>
          ))}
        </Stack>
      </Checkbox.Group>
      <Button
        loading={saving}
        onClick={handleSave}
      >
        Save
      </Button>
    </Stack>
  );
};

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
