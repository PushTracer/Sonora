import { create } from "zustand";
import type { FavFolder, FolderTrackItem, LocalPlaylist, LocalPlaylistTrackView, PlayHistoryEntry, Track } from "../lib/ipc";

export type LibraryViewMode = "folder" | "playlist" | "history" | "search";

interface LibraryStoreState {
  folders: FavFolder[];
  playlists: LocalPlaylist[];
  history: PlayHistoryEntry[];
  selectedFolderId: number | null;
  selectedPlaylistId: string | null;
  folderTracks: FolderTrackItem[];
  playlistTracks: LocalPlaylistTrackView[];
  searchResults: Track[];
  searchQuery: string;
  syncing: boolean;
  viewMode: LibraryViewMode;
  setFolders: (folders: FavFolder[]) => void;
  setPlaylists: (playlists: LocalPlaylist[]) => void;
  setHistory: (history: PlayHistoryEntry[]) => void;
  setSelectedFolderId: (id: number | null) => void;
  setSelectedPlaylistId: (id: string | null) => void;
  setFolderTracks: (tracks: FolderTrackItem[]) => void;
  setPlaylistTracks: (tracks: LocalPlaylistTrackView[]) => void;
  setSearchResults: (results: Track[], query?: string) => void;
  setSyncing: (syncing: boolean) => void;
  setViewMode: (mode: LibraryViewMode) => void;
}

export const useLibraryStore = create<LibraryStoreState>((set) => ({
  folders: [],
  playlists: [],
  history: [],
  selectedFolderId: null,
  selectedPlaylistId: null,
  folderTracks: [],
  playlistTracks: [],
  searchResults: [],
  searchQuery: "",
  syncing: false,
  viewMode: "folder",
  setFolders: (folders) => set({ folders }),
  setPlaylists: (playlists) => set({ playlists }),
  setHistory: (history) => set({ history }),
  setSelectedFolderId: (selectedFolderId) => set({ selectedFolderId, viewMode: "folder" }),
  setSelectedPlaylistId: (selectedPlaylistId) => set({ selectedPlaylistId, viewMode: "playlist" }),
  setFolderTracks: (folderTracks) => set({ folderTracks }),
  setPlaylistTracks: (playlistTracks) => set({ playlistTracks }),
  setSearchResults: (searchResults, searchQuery = "") => set({ searchResults, searchQuery, viewMode: "search" }),
  setSyncing: (syncing) => set({ syncing }),
  setViewMode: (viewMode) => set({ viewMode }),
}));
