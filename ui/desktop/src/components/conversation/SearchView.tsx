import React, {
  useState,
  useEffect,
  useLayoutEffect,
  PropsWithChildren,
  useCallback,
  useMemo,
  useRef,
} from 'react';
import { createPortal } from 'react-dom';
import { firstPress } from '../../shortcuts/firstPress';
import { matches } from '../../shortcuts/match';
import SearchBar from './SearchBar';
import {
  FindClearance,
  SearchHighlighter,
  SEARCH_UI_ATTRIBUTE,
} from '../../utils/searchHighlighter';
import '../../styles/search.css';

/**
 * Props for the SearchView component
 */
interface SearchViewProps {
  /** Optional CSS class name */
  className?: string;
  /** Optional callback for search term changes */
  onSearch?: (term: string, caseSensitive: boolean) => void;
  /** Optional callback for navigating between search results */
  onNavigate?: (direction: 'next' | 'prev') => void;
  /** Current search results state */
  searchResults?: {
    count: number;
    currentIndex: number;
  } | null;
  /** Placeholder text for the search input */
  placeholder?: string;
  /**
   * How many characters this surface needs before it searches. Defaults to
   * {@link DEFAULT_MIN_SEARCH_LENGTH}, which is what the highlighting surfaces
   * (the chat, a saved transcript) can afford; a surface that only filters a
   * list of rows passes 1 so a one-character query reaches its matcher.
   */
  minSearchLength?: number;
}

interface SearchContainerElement extends HTMLDivElement {
  _searchHighlighter: SearchHighlighter | null;
}

/**
 * The transcript cell the find bar floats in: the `ScrollArea` ROOT that both
 * hosts (`BaseChat`, `SessionHistoryView`) mark `data-preview-transcript`. It is
 * positioned, and it is OUTSIDE the scrolling viewport.
 */
export const FIND_OVERLAY_HOST = '[data-preview-transcript]';

/**
 * Find in chat (spec 3.16): wraps a transcript in a searchable container whose
 * bar appears on Cmd/Ctrl+F as an overlay at the transcript's top right (see
 * `SearchBar`), with case-sensitive search and match navigation, debounced for
 * long chats.
 *
 * It is the transcript's find and nothing else: only the live chat
 * (`BaseChat`) and a saved transcript (`SessionHistoryView`) mount it. A list
 * of rows filters with the band's `FilterInput` instead
 * (`styles/searchBarNote.test.ts` holds that line).
 */
function mountFindBar(bar: React.ReactElement, host: HTMLElement | null): React.ReactNode {
  return host ? createPortal(bar, host) : bar;
}

export const SearchView: React.FC<PropsWithChildren<SearchViewProps>> = ({
  className = '',
  children,
  onSearch,
  onNavigate,
  searchResults,
  placeholder,
  minSearchLength,
}) => {
  const [isSearchVisible, setIsSearchVisible] = useState(false);
  const [initialSearchTerm, setInitialSearchTerm] = useState('');
  const [internalSearchResults, setInternalSearchResults] = useState<{
    currentIndex: number;
    count: number;
  } | null>(null);

  const searchInputRef: React.RefObject<HTMLInputElement> = React.useRef<HTMLInputElement>(
    null
  ) as React.RefObject<HTMLInputElement>;
  const highlighterRef = React.useRef<SearchHighlighter | null>(null);
  const highlightTimerRef = React.useRef<number | null>(null);
  const containerRef = React.useRef<SearchContainerElement | null>(null);
  // Where the bar is mounted (vision V2-02). Rendered in place, inside the
  // scrolled content, it scrolled away with the conversation: the moment a
  // search starts, `SearchHighlighter` sets the viewport to `position:
  // relative` (its match marks are positioned against the scrolled content),
  // and that made the VIEWPORT the bar's containing block. Typing jumped to the
  // first match and the bar left the screen with the text. So the bar is
  // portalled into the transcript cell, which is positioned and does not
  // scroll. Without such a cell (a bare mount, as in the unit tests) it renders
  // in place.
  const [overlayHost, setOverlayHost] = useState<HTMLElement | null>(null);
  const overlayHostRef = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    const host = containerRef.current?.closest<HTMLElement>(FIND_OVERLAY_HOST) ?? null;
    overlayHostRef.current = host;
    setOverlayHost(host);
  }, []);
  // The find session's hold on the bar (vision V2-R5-4): where the bar is, so the
  // match find shows is never left under it, and the room it asked of the
  // transcript's top, given back when the bar closes. One per mount, shared by
  // every highlighter a term creates. Only a bar that floats over a transcript
  // cell has a position worth dodging; one rendered in place scrolls with the
  // text, so there is none.
  const clearance = useMemo(
    () =>
      new FindClearance(
        () => overlayHostRef.current?.querySelector(`[${SEARCH_UI_ATTRIBUTE}]`) ?? null
      ),
    []
  );
  const lastSearchRef = React.useRef<{ term: string; caseSensitive: boolean }>({
    term: '',
    caseSensitive: false,
  });

  const scheduleHighlight = useCallback(
    (term: string, caseSensitive: boolean, highlighter: SearchHighlighter, immediate = false) => {
      if (highlightTimerRef.current !== null) {
        window.clearTimeout(highlightTimerRef.current);
        highlightTimerRef.current = null;
      }

      const performHighlight = () => {
        if (
          highlighterRef.current !== highlighter ||
          lastSearchRef.current.term !== term ||
          lastSearchRef.current.caseSensitive !== caseSensitive
        ) {
          return;
        }

        const highlights = highlighter.highlight(term, caseSensitive);
        const count = highlights.length;

        if (count > 0) {
          setInternalSearchResults({
            currentIndex: 1,
            count,
          });
          highlighter.setCurrentMatch(0, true);
        } else {
          setInternalSearchResults(null);
        }
      };

      if (immediate) {
        performHighlight();
        return;
      }

      highlightTimerRef.current = window.setTimeout(() => {
        highlightTimerRef.current = null;
        performHighlight();
      }, 150);
    },
    []
  );

  /**
   * Handles the search operation when a user enters a search term.
   * Uses debouncing to prevent excessive highlighting operations.
   * @param term - The text to search for
   * @param caseSensitive - Whether to perform a case-sensitive search
   */
  const handleSearch = useCallback(
    (term: string, caseSensitive: boolean) => {
      // Store the latest search parameters
      const isCaseChange =
        term === lastSearchRef.current.term &&
        caseSensitive !== lastSearchRef.current.caseSensitive;

      lastSearchRef.current = { term, caseSensitive };

      // Call the onSearch callback if provided
      onSearch?.(term, caseSensitive);

      // If empty, clear everything and return
      if (!term) {
        if (highlightTimerRef.current !== null) {
          window.clearTimeout(highlightTimerRef.current);
          highlightTimerRef.current = null;
        }
        setInternalSearchResults(null);
        if (highlighterRef.current) {
          highlighterRef.current.clearHighlights();
        }
        return;
      }

      const container = containerRef.current;
      if (!container) return;

      // For case sensitivity changes, reuse existing highlighter
      if (isCaseChange && highlighterRef.current) {
        scheduleHighlight(term, caseSensitive, highlighterRef.current, true);
        return;
      }

      // Otherwise create new highlighter
      if (highlighterRef.current) {
        highlighterRef.current.clearHighlights();
        highlighterRef.current.destroy();
      }

      highlighterRef.current = new SearchHighlighter(
        container,
        (count) => {
          // Only update if this is still the latest search
          if (
            lastSearchRef.current.term === term &&
            lastSearchRef.current.caseSensitive === caseSensitive
          ) {
            if (count > 0) {
              setInternalSearchResults({
                currentIndex: 1,
                count,
              });
            } else {
              setInternalSearchResults(null);
            }
          }
        },
        clearance
      );

      scheduleHighlight(term, caseSensitive, highlighterRef.current);
    },
    [clearance, onSearch, scheduleHighlight]
  );

  /**
   * Navigates between search results in the specified direction.
   * @param direction - Direction to navigate ('next' or 'prev')
   */
  const handleNavigate = useCallback(
    (direction: 'next' | 'prev') => {
      // If external navigation is provided, use that
      if (onNavigate) {
        onNavigate(direction);
        return;
      }

      // Otherwise use internal navigation
      if (!internalSearchResults || !highlighterRef.current) return;

      let newIndex: number;
      if (direction === 'next') {
        newIndex = (internalSearchResults.currentIndex % internalSearchResults.count) + 1;
      } else {
        newIndex =
          internalSearchResults.currentIndex === 1
            ? internalSearchResults.count
            : internalSearchResults.currentIndex - 1;
      }

      setInternalSearchResults({
        ...internalSearchResults,
        currentIndex: newIndex,
      });

      highlighterRef.current.setCurrentMatch(newIndex - 1, true);
    },
    [internalSearchResults, onNavigate]
  );

  // Create stable refs for the handlers to avoid memory leaks
  const handlersRef = useRef({
    handleFindCommand: () => {
      if (isSearchVisible && searchInputRef.current) {
        searchInputRef.current.focus();
        searchInputRef.current.select();
      } else {
        setIsSearchVisible(true);
      }
    },
    handleFindNext: () => {
      if (isSearchVisible) {
        handleNavigate('next');
      }
    },
    handleFindPrevious: () => {
      if (isSearchVisible) {
        handleNavigate('prev');
      }
    },
    handleUseSelectionFind: () => {
      const selection = window.getSelection()?.toString().trim();
      if (selection) {
        setInitialSearchTerm(selection);
      }
    },
  });

  // Update the refs with current values
  useEffect(() => {
    handlersRef.current.handleFindCommand = () => {
      if (isSearchVisible && searchInputRef.current) {
        searchInputRef.current.focus();
        searchInputRef.current.select();
      } else {
        setIsSearchVisible(true);
      }
    };
    handlersRef.current.handleFindNext = () => {
      if (isSearchVisible) {
        handleNavigate('next');
      }
    };
    handlersRef.current.handleFindPrevious = () => {
      if (isSearchVisible) {
        handleNavigate('prev');
      }
    };
    handlersRef.current.handleUseSelectionFind = () => {
      const selection = window.getSelection()?.toString().trim();
      if (selection) {
        setInitialSearchTerm(selection);
      }
    };
  });

  const handleFindCommand = useCallback(() => {
    handlersRef.current.handleFindCommand();
  }, []);

  const handleFindNext = useCallback(() => {
    handlersRef.current.handleFindNext();
  }, []);

  const handleFindPrevious = useCallback(() => {
    handlersRef.current.handleFindPrevious();
  }, []);

  const handleUseSelectionFind = useCallback(() => {
    handlersRef.current.handleUseSelectionFind();
  }, []);

  /**
   * Closes the search interface and cleans up highlights.
   */
  const handleCloseSearch = useCallback(() => {
    setIsSearchVisible(false);
    setInternalSearchResults(null);
    lastSearchRef.current = { term: '', caseSensitive: false };

    if (highlighterRef.current) {
      highlighterRef.current.clearHighlights();
      highlighterRef.current.destroy();
      highlighterRef.current = null;
    }
    // Give back the room find made above the transcript.
    clearance.release();

    // Clear search when closing
    onSearch?.('', false);
  }, [clearance, onSearch]);

  // Clean up highlighter on unmount
  useEffect(() => {
    return () => {
      if (highlightTimerRef.current !== null) {
        window.clearTimeout(highlightTimerRef.current);
      }
      if (highlighterRef.current) {
        highlighterRef.current.destroy();
        highlighterRef.current = null;
      }
      clearance.release();
    };
  }, [clearance]);

  // Listen for keyboard events
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      const press = firstPress(e);

      // Handle ⌘F/Ctrl+F to show/focus search
      if (matches(press, 'find.open')) {
        e.preventDefault();
        if (isSearchVisible && searchInputRef.current) {
          // If search is already visible, focus and select the input
          searchInputRef.current.focus();
          searchInputRef.current.select();
        } else {
          // Otherwise show the search UI
          setIsSearchVisible(true);
        }
        return;
      }

      // Handle ⌘E to use selection for find (Mac only)
      if (matches(press, 'find.selection')) {
        // Don't handle ⌘E if we're in the search input - let the native behavior work
        if (e.target instanceof HTMLInputElement && e.target.id === 'search-input') {
          return;
        }

        e.preventDefault();
        handleUseSelectionFind();
        return;
      }

      // Find next and previous (⌘G and ⇧⌘G, Ctrl+G and Ctrl+Shift+G), while the bar is open
      if (!isSearchVisible) return;
      if (matches(press, 'find.next')) {
        e.preventDefault();
        handleNavigate('next');
      } else if (matches(press, 'find.previous')) {
        e.preventDefault();
        handleNavigate('prev');
      }
    };

    window.addEventListener('keydown', handleKeyDown);
    return () => {
      window.removeEventListener('keydown', handleKeyDown);
    };
  }, [isSearchVisible, handleNavigate, handleSearch, handleUseSelectionFind]);

  // Listen for Find menu commands
  useEffect(() => {
    const disposers = [
      window.electron.on('find-command', handleFindCommand),
      window.electron.on('find-next', handleFindNext),
      window.electron.on('find-previous', handleFindPrevious),
      window.electron.on('use-selection-find', handleUseSelectionFind),
    ];
    return () => disposers.forEach((d) => d());
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []); // Empty dependency array - handlers are stable due to useCallback and useRef

  return (
    <div
      ref={(el) => {
        if (el) {
          containerRef.current = el as SearchContainerElement;
          // Expose the highlighter instance
          containerRef.current._searchHighlighter = highlighterRef.current;
        }
      }}
      className={`search-container ${className}`}
    >
      {isSearchVisible &&
        mountFindBar(
          <SearchBar
            onSearch={handleSearch}
            onClose={handleCloseSearch}
            onNavigate={handleNavigate}
            searchResults={searchResults || internalSearchResults || undefined}
            inputRef={searchInputRef}
            initialSearchTerm={initialSearchTerm}
            placeholder={placeholder}
            minSearchLength={minSearchLength}
          />,
          overlayHost
        )}
      {children}
    </div>
  );
};
