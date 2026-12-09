import {
  ActionIcon,
  Badge,
  Button,
  Card,
  Group,
  Menu,
  Select,
  Stack,
  Text,
  TextInput,
  Textarea,
  Title,
} from '@mantine/core';
import { useForm } from '@mantine/form';
import { modals } from '@mantine/modals';
import { memo, useMemo, useState } from 'react';
import useBookmarkStore from '../store/store';
import { AnimatePresence, motion } from 'motion/react';
import { CARD_HEIGHT, cardMotionStyle } from '../config/config';
import {
  bookmarkStatus,
  displayHost,
  folderOptions,
  groupSources,
  isDeleted,
} from '../helpers/helpers';
import {
  deleteBookmark,
  moveBookmark,
  openBookmark,
  purgeBookmark,
  restoreBookmark,
  updateBookmark,
} from '../services/bookmarkServices';
import SourceBadges from './SourceBadges';

const MoveToFolderForm = ({ bookmark }) => {
  const folders = useBookmarkStore((state) => state.folders);
  const [value, setValue] = useState(
    bookmark.folderId == null ? 'unfiled' : String(bookmark.folderId)
  );

  const data = useMemo(
    () => [{ value: 'unfiled', label: 'Unfiled' }, ...folderOptions(folders)],
    [folders]
  );

  const handleMove = async () => {
    modals.closeAll();
    await moveBookmark(bookmark.id, value === 'unfiled' ? null : Number(value));
  };

  return (
    <Stack>
      <Select
        label='Folder'
        data={data}
        value={value}
        onChange={setValue}
        allowDeselect={false}
        comboboxProps={{ withinPortal: false }}
      />
      <Button onClick={handleMove}>Move</Button>
    </Stack>
  );
};

const openMoveModal = (bookmark) => {
  modals.open({
    title: 'Move to folder',
    centered: true,
    children: <MoveToFolderForm bookmark={bookmark} />,
  });
};

const EditBookmarkForm = ({ bookmark }) => {
  const form = useForm({
    initialValues: {
      name: bookmark.name,
      description: bookmark.description,
    },
    validate: {
      name: (value) => (value.trim() ? null : 'Enter a name'),
    },
  });

  const handleSubmit = async ({ name, description }) => {
    // The dialog stays open if the save fails, so the edits are not lost.
    const saved = await updateBookmark(bookmark, {
      name: name.trim(),
      description: description.trim(),
    });
    if (saved) {
      modals.closeAll();
    }
  };

  return (
    <form onSubmit={form.onSubmit(handleSubmit)}>
      <Stack>
        <TextInput
          label='Name'
          data-autofocus
          {...form.getInputProps('name')}
        />
        <Textarea
          label='Description'
          autosize
          minRows={2}
          maxRows={6}
          {...form.getInputProps('description')}
        />
        <TextInput
          label='Link'
          value={bookmark.link}
          readOnly
          description="The link can't be changed here. Browser copies are matched by link, so a changed link would come back as a new bookmark on the next sync."
        />
        <Button type='submit'>Save</Button>
      </Stack>
    </form>
  );
};

const openEditModal = (bookmark) => {
  modals.open({
    title: 'Edit bookmark',
    centered: true,
    children: <EditBookmarkForm bookmark={bookmark} />,
  });
};

const browsersHolding = (bookmark) =>
  groupSources(bookmark.sources ?? [])
    .filter((source) => source.present)
    .map((source) => source.label);

const confirmDelete = (bookmark) => {
  const browsers = browsersHolding(bookmark);

  modals.openConfirmModal({
    title: 'Delete bookmark',
    centered: true,
    children: (
      <Stack gap='xs'>
        <Text size='sm'>Delete &quot;{bookmark.name}&quot; from this app?</Text>
        {browsers.length > 0 && (
          <Text
            size='sm'
            c='dimmed'
          >
            It will also be removed from: {browsers.join(', ')} (on the next
            sync, once each browser is closed).
          </Text>
        )}
      </Stack>
    ),
    labels: { confirm: 'Delete', cancel: 'Cancel' },
    confirmProps: { color: 'red' },
    onConfirm: () => deleteBookmark(bookmark),
  });
};

const confirmPurge = (bookmark) => {
  modals.openConfirmModal({
    title: 'Delete permanently',
    centered: true,
    children: (
      <Text size='sm'>
        Permanently delete &quot;{bookmark.name}&quot;? This cannot be undone.
      </Text>
    ),
    labels: { confirm: 'Delete permanently', cancel: 'Cancel' },
    confirmProps: { color: 'red' },
    onConfirm: () => purgeBookmark(bookmark),
  });
};

const BookmarksList = ({ bookmarks }) => {
  const initialAnimation = useMemo(() => ({ opacity: 0, y: 20 }), []);

  return (
    <AnimatePresence mode='popLayout'>
      {bookmarks.map((bookmark) => (
        <motion.div
          layout
          style={cardMotionStyle}
          key={bookmark.id}
          initial={initialAnimation}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: 20 }}
          whileHover={{ scale: 1.01 }}
        >
          <Card
            h={CARD_HEIGHT}
            shadow='sm'
            padding='lg'
            radius='md'
            withBorder
            display='flex'
          >
            <Stack
              gap='xs'
              style={{
                flex: 1,
                minWidth: 0,
                minHeight: 0,
                overflowY: 'auto',
              }}
            >
              <Group
                justify='space-between'
                align='flex-start'
                wrap='nowrap'
              >
                <Title
                  order={4}
                  tt='capitalize'
                  lineClamp={2}
                >
                  {bookmark.name}
                </Title>
                <Menu
                  position='bottom-end'
                  withinPortal
                >
                  <Menu.Target>
                    <ActionIcon
                      variant='subtle'
                      color='gray'
                      aria-label='Bookmark actions'
                    >
                      ⋯
                    </ActionIcon>
                  </Menu.Target>
                  <Menu.Dropdown>
                    <Menu.Item onClick={() => openBookmark(bookmark)}>
                      Open link
                    </Menu.Item>
                    {isDeleted(bookmark) ? (
                      <>
                        <Menu.Item onClick={() => restoreBookmark(bookmark)}>
                          Restore
                        </Menu.Item>
                        <Menu.Item
                          color='red'
                          disabled={browsersHolding(bookmark).length > 0}
                          onClick={() => confirmPurge(bookmark)}
                        >
                          Delete permanently
                        </Menu.Item>
                      </>
                    ) : (
                      <>
                        <Menu.Item onClick={() => openEditModal(bookmark)}>
                          Edit
                        </Menu.Item>
                        <Menu.Item onClick={() => openMoveModal(bookmark)}>
                          Move to folder
                        </Menu.Item>
                        <Menu.Item
                          color='red'
                          onClick={() => confirmDelete(bookmark)}
                        >
                          Delete
                        </Menu.Item>
                      </>
                    )}
                  </Menu.Dropdown>
                </Menu>
              </Group>
              <Text
                size='xs'
                c='dimmed'
                truncate='end'
              >
                {displayHost(bookmark.link)}
              </Text>
              {bookmark.description && (
                <Text
                  size='xs'
                  lineClamp={2}
                >
                  {bookmark.description}
                </Text>
              )}
              {isDeleted(bookmark) ? (
                <>
                  <Badge
                    color='red'
                    variant='light'
                    w='fit-content'
                  >
                    Deleted
                  </Badge>
                  {browsersHolding(bookmark).length > 0 && (
                    <Text
                      size='xs'
                      c='dimmed'
                    >
                      Still in: {browsersHolding(bookmark).join(', ')} (removed once
                      closed)
                    </Text>
                  )}
                </>
              ) : (
                bookmarkStatus(bookmark) === 'removed' && (
                  <Badge
                    color='red'
                    variant='light'
                    w='fit-content'
                  >
                    Removed from browsers
                  </Badge>
                )
              )}
              <SourceBadges sources={bookmark.sources ?? []} />
            </Stack>
          </Card>
        </motion.div>
      ))}
    </AnimatePresence>
  );
};
export default memo(BookmarksList);
