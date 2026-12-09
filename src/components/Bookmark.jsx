import {
  Flex,
  Group,
  Pagination,
  SegmentedControl,
  SimpleGrid,
  Text,
} from '@mantine/core';
import { memo, useCallback, useEffect, useMemo } from 'react';
import { useElementSize } from '@mantine/hooks';
import useBookmarkStore from '../store/store';
import usePaginate from '../hooks/usePaginate';
import useBookmarkSearch from '../hooks/useBookmarkSearch';
import { bookmarkStatus, isDeleted, subtreeIds } from '../helpers/helpers';
import { CARD_HEIGHT, GRID_GAP } from '../config/config';
import BookmarksList from './BookmarksList';
import SearchInput from './SearchInput';

const STATUS_FILTERS = [
  { label: 'All', status: 'all' },
  { label: 'In browsers', status: 'synced' },
  { label: 'Removed', status: 'removed' },
  { label: 'Added here', status: 'manual' },
];

const COLUMN_WIDTH = 280;
const MAX_COLUMNS = 4;

const BookmarkPage = () => {
  // The grid is sized from the box it is drawn in, so headers, the sidebar and padding
  // never have to be counted by hand.
  const {
    ref: gridRef,
    width: gridWidth,
    height: gridHeight,
  } = useElementSize();

  const bookmarks = useBookmarkStore((state) => state.bookmarks);
  const folders = useBookmarkStore((state) => state.folders);
  const selectedFolder = useBookmarkStore((state) => state.selectedFolder);
  const statusFilter = useBookmarkStore((state) => state.statusFilter);
  const setStatusFilter = useBookmarkStore((state) => state.setStatusFilter);
  const searchQuery = useBookmarkStore((state) => state.searchQuery);

  // Search runs first, so counts, folder/status filters and paging all see its results.
  // Fuse returns results best match first, and the filters below keep that order.
  const searchedBookmarks = useBookmarkSearch(bookmarks, searchQuery);

  // A folder's grid includes bookmarks in its subfolders, matching the sidebar count.
  const folderIds = useMemo(
    () =>
      typeof selectedFolder === 'number'
        ? subtreeIds(folders, selectedFolder)
        : null,
    [folders, selectedFolder]
  );

  const folderBookmarks = useMemo(() => {
    if (selectedFolder === 'all') {
      return searchedBookmarks;
    }
    if (selectedFolder === 'unfiled') {
      return searchedBookmarks.filter((bookmark) => bookmark.folderId == null);
    }
    return searchedBookmarks.filter(
      (bookmark) => bookmark.folderId != null && folderIds.has(bookmark.folderId)
    );
  }, [searchedBookmarks, selectedFolder, folderIds]);

  // Deleted bookmarks only show under Removed, so All and its count leave them out.
  const counts = useMemo(() => {
    const counts = {
      all: 0,
      synced: 0,
      removed: 0,
      manual: 0,
    };
    for (const bookmark of folderBookmarks) {
      if (!isDeleted(bookmark)) {
        counts.all += 1;
      }
      counts[bookmarkStatus(bookmark)] += 1;
    }
    return counts;
  }, [folderBookmarks]);

  const filteredBookmarks = useMemo(() => {
    if (statusFilter === 'all') {
      return folderBookmarks.filter((bookmark) => !isDeleted(bookmark));
    }
    return folderBookmarks.filter(
      (bookmark) => bookmarkStatus(bookmark) === statusFilter
    );
  }, [folderBookmarks, statusFilter]);

  const totalItems = filteredBookmarks.length;
  // Columns that fit at least COLUMN_WIDTH each: n cards take n * width + (n - 1) gaps.
  const columns = Math.min(
    MAX_COLUMNS,
    Math.max(1, Math.floor((gridWidth + GRID_GAP) / (COLUMN_WIDTH + GRID_GAP)))
  );
  // Rows that fit: each card and the gap under it take one pitch, the last row's gap is not
  // needed, so the gap is added back before dividing.
  const rows = Math.max(
    1,
    Math.floor((gridHeight + GRID_GAP) / (CARD_HEIGHT + GRID_GAP))
  );
  const itemsPerPage = columns * rows;
  // Rows share the measured height evenly, so the leftover from the floor above goes into the
  // cards instead of an empty strip under the grid. Never shorter than CARD_HEIGHT.
  const rowHeight = Math.max(
    CARD_HEIGHT,
    Math.floor((gridHeight + GRID_GAP) / rows - GRID_GAP)
  );

  const { pagination, currentBookmarks, totalPages } = usePaginate(
    totalItems,
    itemsPerPage,
    filteredBookmarks
  );

  useEffect(() => {
    if (totalPages > 0) {
      pagination.setPage(1);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [statusFilter, selectedFolder, searchQuery]);

  const handlePageChange = useCallback(
    (page) => {
      pagination.setPage(page);
    },
    [pagination]
  );

  const segmentedData = useMemo(
    () =>
      STATUS_FILTERS.map(({ label, status }) => ({
        value: status,
        label: `${label} (${counts[status]})`,
      })),
    [counts]
  );

  const memoizedFlex = useMemo(
    () => (
      <Flex
        direction='column'
        p='md'
        style={{ flex: 1, minHeight: 0 }}
      >
        <Group
          justify='space-between'
          mb='sm'
          wrap='wrap'
        >
          <SearchInput />
          <SegmentedControl
            value={statusFilter}
            onChange={setStatusFilter}
            data={segmentedData}
          />
        </Group>

        <div
          ref={gridRef}
          style={{
            flexGrow: 1,
            flexShrink: 1,
            minHeight: 0,
            overflowY: 'auto',
            // Margin sits outside the measured box, so it never counts toward the rows.
            marginBottom: 'var(--mantine-spacing-sm)',
          }}
        >
          {totalItems === 0 ? (
            <Text
              c='dimmed'
              ta='center'
              mt='xl'
            >
              {searchQuery.trim()
                ? `No bookmarks match “${searchQuery.trim()}”`
                : 'No bookmarks here yet'}
            </Text>
          ) : (
            <SimpleGrid
              cols={columns}
              spacing={GRID_GAP}
              style={{ gridAutoRows: rowHeight }}
            >
              <BookmarksList bookmarks={currentBookmarks} />
            </SimpleGrid>
          )}
        </div>

        <Pagination
          total={totalPages}
          value={pagination.active}
          onChange={handlePageChange}
        />
      </Flex>
    ),
    [
      currentBookmarks,
      columns,
      rowHeight,
      gridRef,
      pagination.active,
      totalPages,
      totalItems,
      statusFilter,
      searchQuery,
      segmentedData,
      setStatusFilter,
      handlePageChange,
    ]
  );

  return memoizedFlex;
};

export default memo(BookmarkPage);
