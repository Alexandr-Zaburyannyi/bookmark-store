import { usePagination } from '@mantine/hooks';
import { useEffect, useMemo } from 'react';

const usePaginate = (totalItems, itemsPerPage, bookmarks) => {
  const totalPages = Math.ceil(totalItems / itemsPerPage);
  const pageCount = Math.max(1, totalPages);

  const pagination = usePagination({
    total: pageCount,
    initialPage: 1,
  });
  const { active, setPage } = pagination;

  // Mantine clamps only inside setPage, so a page that no longer exists (after a delete, a
  // filter, or a smaller window) would show an empty grid. Bring the stored page back in range.
  const activePage = Math.min(active, pageCount);
  useEffect(() => {
    if (activePage !== active) {
      setPage(activePage);
    }
  }, [active, activePage, setPage]);

  const start = (activePage - 1) * itemsPerPage;
  const end = start + itemsPerPage;

  const currentBookmarks = useMemo(() => {
    return bookmarks.slice(start, end);
  }, [start, end, bookmarks]);

  return {
    pagination: { ...pagination, active: activePage },
    currentBookmarks,
    totalPages,
  };
};
export default usePaginate;
