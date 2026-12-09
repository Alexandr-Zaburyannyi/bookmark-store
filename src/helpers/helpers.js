export const groupSources = (sources) => {
  const bySourceId = new Map();

  for (const source of sources) {
    const existing = bySourceId.get(source.sourceId);
    if (existing) {
      existing.present = existing.present || source.present;
      if (!existing.folders.includes(source.folderPath)) {
        existing.folders.push(source.folderPath);
      }
    } else {
      bySourceId.set(source.sourceId, {
        sourceId: source.sourceId,
        browser: source.browser,
        profile: source.profile,
        present: source.present,
        folders: [source.folderPath],
      });
    }
  }

  const grouped = Array.from(bySourceId.values());

  const profilesPerBrowser = new Map();
  for (const source of grouped) {
    profilesPerBrowser.set(
      source.browser,
      (profilesPerBrowser.get(source.browser) ?? 0) + 1
    );
  }

  return grouped.map((source) => {
    const showProfile =
      source.profile !== 'Default' &&
      profilesPerBrowser.get(source.browser) > 1;

    return {
      sourceId: source.sourceId,
      label: showProfile
        ? `${source.browser} · ${source.profile}`
        : source.browser,
      present: source.present,
      folders: source.folders,
    };
  });
};

export const isDeleted = (bookmark) => bookmark.deletedAt != null;

export const bookmarkStatus = (bookmark) => {
  if (isDeleted(bookmark)) {
    return 'removed';
  }
  const sources = bookmark.sources ?? [];
  if (sources.length === 0) {
    return 'manual';
  }
  return sources.some((source) => source.present) ? 'synced' : 'removed';
};

// A scheme other than http or https, such as javascript: or mailto:, is refused rather than given
// an https:// prefix. A port (localhost:3000) still counts as a host.
const OTHER_SCHEME = /^[a-z][a-z0-9+.-]*:(?!\d)/i;

// Only web addresses can be saved, because only web addresses are opened from the app.
export const normalizeLink = (raw) => {
  const value = raw.trim();
  if (!value) {
    return null;
  }

  let candidate = value;
  if (!/^https?:\/\//i.test(value)) {
    if (OTHER_SCHEME.test(value)) {
      return null;
    }
    candidate = `https://${value}`;
  }

  try {
    const url = new URL(candidate);
    if (url.protocol !== 'https:' && url.protocol !== 'http:') {
      return null;
    }
    if (url.username || url.password) {
      return null;
    }
    return candidate;
  } catch {
    return null;
  }
};

export const displayHost = (link) => {
  try {
    return new URL(link).hostname.replace(/^www\./, '') || link;
  } catch {
    return link;
  }
};

export const buildFolderTree = (folders) => {
  const nodes = new Map(
    folders.map((folder) => [folder.id, { ...folder, children: [] }])
  );
  const roots = [];

  for (const node of nodes.values()) {
    const parent = node.parentId == null ? null : nodes.get(node.parentId);
    (parent ? parent.children : roots).push(node);
  }

  const sortByPosition = (list) => {
    list.sort((a, b) => a.position - b.position || a.id - b.id);
    list.forEach((node) => sortByPosition(node.children));
  };
  sortByPosition(roots);

  return roots;
};

const groupByParent = (folders) => {
  const byParent = new Map();
  for (const folder of folders) {
    const key = folder.parentId ?? null;
    byParent.set(key, [...(byParent.get(key) ?? []), folder]);
  }
  return byParent;
};

// The parents of a folder, nearest first, up to the top-level folder.
export const ancestorIds = (folders, folderId) => {
  const parentOf = new Map(folders.map((folder) => [folder.id, folder.parentId]));
  const ids = [];
  let parentId = parentOf.get(folderId);
  while (parentId != null) {
    ids.push(parentId);
    parentId = parentOf.get(parentId);
  }
  return ids;
};

export const subtreeIds = (folders, folderId) => {
  const byParent = groupByParent(folders);
  const ids = new Set();
  const pending = [folderId];
  while (pending.length > 0) {
    const id = pending.pop();
    if (ids.has(id)) {
      continue;
    }
    ids.add(id);
    for (const child of byParent.get(id) ?? []) {
      pending.push(child.id);
    }
  }
  return ids;
};

export const subtreeCounts = (folders) => {
  const byParent = groupByParent(folders);
  const counts = new Map();

  const total = (folder) => {
    const sum = (byParent.get(folder.id) ?? []).reduce(
      (acc, child) => acc + total(child),
      folder.bookmarkCount
    );
    counts.set(folder.id, sum);
    return sum;
  };
  (byParent.get(null) ?? []).forEach(total);

  return counts;
};

export const folderOptions = (folders) => {
  const options = [];
  const walk = (nodes, prefix) => {
    for (const node of nodes) {
      const path = prefix ? `${prefix} / ${node.name}` : node.name;
      options.push({ value: String(node.id), label: path });
      walk(node.children, path);
    }
  };
  walk(buildFolderTree(folders), '');
  return options;
};
