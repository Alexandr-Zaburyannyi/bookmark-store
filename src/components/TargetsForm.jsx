import { Button, Checkbox, Stack, Text, Tooltip } from '@mantine/core';
import { useEffect, useState } from 'react';
import useBookmarkStore from '../store/store';
import { loadSources } from '../services/bookmarkServices';

const TargetsForm = ({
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

export default TargetsForm;
