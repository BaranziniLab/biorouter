import {
  Component as ReactComponent,
  useContext,
  useDeferredValue,
  useId,
  useState,
  type ReactNode,
} from 'react';
import type { ArtifactSource } from '../components/artifacts/artifactTypes';
import { Note } from '../components/ui/note';
import { choiceOf } from './ask/ask';
import { controlsWords } from './ask/answerWords';
import { AskBlock, type AskBlockProps } from './ask/AskBlock';
import { ControlsRow } from './ask/ControlsRow';
import type { Answer, Ask, AskField, Option } from './ask/types';
import { AskStateContext, useAskPane } from './askPane';
import { askAboutFigure, followUpText, sendValues, spokenTitle } from './composerDraft';
import { FigurePlaceContext } from './figurePlace';
import { InlineQuestion, type Question } from './InlineQuestion';
import { record } from './data';
import { resolveComponent, resolveComponents } from './engine';
import { controlPaths, controlsOf, isMovedBy, withValue } from './movedParts';
import {
  CATALOG_ID,
  VERSION,
  type Component,
  type Prompt,
  type RendererAction,
  type Surface,
} from './protocol';
import { usePartStyle } from './science/useLook';
import { ScientificView, viewTitle } from './ScientificView';
import { surfaceAsk } from './surfaceAsk';
import { displayField, DraftButton, type Draft } from './SurfaceControls';
import './a2ui.css';

/** How far a view's question has come, and where its answer goes. */
export interface Asking extends Pick<
  AskBlockProps,
  'state' | 'host' | 'draft' | 'skip' | 'skipped'
> {
  send(words: string, answer: Answer, ask: Ask): boolean | Promise<boolean>;
}

export interface SurfaceViewProps {
  surface: Surface;
  onPrompt?: Prompt;
  /** Set where a call waits for the answer. Otherwise the answer is a message of this chat. */
  asking?: Asking;
  readOnly?: boolean;
  /** The enclosing resource may supply an independently verified page for its root only. */
  figure?: ReactNode;
  /** One component alone, as a tab of the side panel shows it. */
  only?: string;
  place?: 'chat' | 'panel';
  /** Where this surface stands in its chat, so a view opened from it has a tab of its own. */
  viewKey?: string;
  onOpenArtifact?: (artifact: ArtifactSource) => void;
}

const unavailable = (
  <p className="br-a2ui-fallback">
    This interactive view could not be displayed. Ask for a text summary.
  </p>
);

// A broken visualization must not take the conversation or the composer down with it.
class SurfaceBoundary extends ReactComponent<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    return this.state.failed ? unavailable : this.props.children;
  }
}

export function SurfaceView(props: SurfaceViewProps) {
  // A later answer can reuse every ID, including a decision's values. Reset
  // component-local selections along with field bindings on source replacement.
  const [source, setSource] = useState({ surface: props.surface, revision: 0 });
  const place = useContext(FigurePlaceContext);
  if (props.surface !== source.surface) {
    setSource({ surface: props.surface, revision: source.revision + 1 });
    return null;
  }
  if (props.surface.catalogId !== CATALOG_ID) return unavailable;
  return (
    <SurfaceBoundary key={source.revision}>
      <FigurePlaceContext.Provider value={props.place ?? place}>
        <LocalSurface {...props} />
      </FigurePlaceContext.Provider>
    </SurfaceBoundary>
  );
}

/** A part of the page that takes a look: a tone, a size of text, a width. */
function Box({ item, children }: { item: Component; children: ReactNode }) {
  const style = usePartStyle(item);
  return (
    <div className={`br-a2ui-${item.component.toLowerCase()}`} style={style}>
      {children}
    </div>
  );
}

function Rule({ item }: { item: Component }) {
  return <hr className="br-a2ui-divider" style={usePartStyle(item)} />;
}

function Words({ item }: { item: Component }) {
  return (
    <p className="br-a2ui-text" dir="auto" style={usePartStyle(item, 'var(--text-prose)')}>
      {item.text as string}
    </p>
  );
}

function Remark({ item }: { item: Component }) {
  const style = usePartStyle(item, 'var(--text-supporting)');
  return (
    <Note tone="neutral" style={style?.fontSize ? { lineHeight: 1.5, ...style } : style}>
      <bdi>{item.text as string}</bdi>
    </Note>
  );
}

const fieldTypes = new Set(['TextField', 'ChoicePicker', 'CheckBox']);

function originalView(surface: Surface) {
  try {
    return { edited: surface, nodes: resolveComponents(surface) };
  } catch {
    return { edited: surface, nodes: undefined };
  }
}

function LocalSurface({
  surface,
  onPrompt,
  asking,
  readOnly = false,
  figure,
  only,
  viewKey,
  onOpenArtifact,
}: SurfaceViewProps) {
  const ownKey = useId();
  const pane = useAskPane();
  const standing = useContext(AskStateContext);
  const answers: Asking = asking ?? {
    state: pane ? standing : 'closed',
    host: pane?.host,
    send: (words, _answer, ask) => pane?.send(words, ask.key) ?? false,
    draft: (words) => pane?.edit(words),
  };
  const [view, setView] = useState(() => originalView(surface));
  // Figures follow a control a moment behind it, so moving it stays smooth.
  const drawn = useDeferredValue(view);
  // What is asked does not change while a person answers it. A part shown alone asks nothing.
  const [asks] = useState(() => {
    const found = view.nodes && !only ? surfaceAsk(view.nodes) : undefined;
    const key = `${viewKey ?? ownKey}/${surface.surfaceId}#${found?.ask.key}`;
    return found && { ...found, ask: { ...found.ask, key } };
  });
  const [issue, setIssue] = useState('');
  const [question, setQuestion] = useState<Question | null>(null);
  const { nodes, edited } = view;
  if (!nodes) return unavailable;
  const fieldValues = [...nodes.values()]
    .filter((item) => fieldTypes.has(item.component))
    .map(displayField);
  const editable = !readOnly && !!onPrompt;

  /** Puts a value where other parts of this view read it. It stays in this mounted answer. */
  const write = (path: string, value: unknown) => setView(withValue(edited, nodes, path, value));

  // An older field may share its value with the rest of the view. An edit of a literal one must
  // never overwrite a same-named key in the model. `false`: the value cannot be used.
  function enter(name: string, value: unknown): boolean {
    const input = asks?.inputs.get(name);
    if (!input || value === undefined) return true;
    const original = edited.components.get(input.id)!;
    const path = record(original.value) ? original.value['@path'] : undefined;
    const given =
      input.component === 'ChoicePicker'
        ? (input.options as Option[]).map(choiceOf).find(({ label }) => label === value)?.value
        : value;
    try {
      if (typeof path === 'string') write(path, given);
      else {
        const components = new Map(edited.components);
        components.set(input.id, { ...original, value: given });
        const next = { ...edited, components };
        setView({
          edited: next,
          nodes: new Map(nodes).set(input.id, resolveComponent(next, input.id)),
        });
      }
      setIssue('');
      return true;
    } catch {
      setIssue('That value could not be used here. The previous value is still in place.');
      return false;
    }
  }

  function forComponent(id: string): Draft | undefined {
    if (!editable || !onPrompt) return;
    return (message, name, context, mode) => {
      const event: RendererAction = {
        version: VERSION,
        action: {
          name,
          surfaceId: surface.surfaceId,
          sourceComponentId: id,
          timestamp: new Date().toISOString(),
          context,
        },
      };
      // Bound the selection before the composer turns it into an editable reply.
      // Truncating it could change the meaning of a selected value.
      try {
        if (new TextEncoder().encode(message + JSON.stringify(event)).length > 7600) {
          setIssue(
            'This selection is too large for a draft. Choose fewer items or shorten the text.'
          );
          return;
        }
        setIssue('');
        if (mode === 'review') {
          if (question) {
            setIssue('Finish or cancel the open question before starting another.');
            return;
          }
          setQuestion({ text: followUpText(message, event), event });
        } else {
          onPrompt(message, event);
        }
      } catch {
        setIssue('The draft could not be prepared. Try again in this chat.');
      }
    };
  }

  /** Controls move what they are bound to wherever it is drawn. Only a live chat can use the values. */
  function controls(item: Component) {
    const written = edited.components.get(item.id)!;
    const fields = item.fields as AskField[];
    const paths = controlPaths(written);
    const values = Object.fromEntries(fields.map(({ name, value }) => [name, value]));
    const moved = [...edited.components.values()].find((part) => isMovedBy(part, written));
    const title = moved && nodes?.get(moved.id)?.title;
    return (
      <ControlsRow
        key={item.id}
        fields={written.fields as AskField[]}
        values={values}
        change={(name, value) => {
          try {
            write(paths.get(name)!, value);
          } catch {
            // The figure cannot be drawn with it: it keeps the last value it could be.
          }
        }}
        use={
          editable && onPrompt
            ? () =>
                void sendValues(
                  onPrompt,
                  `${surface.surfaceId}#${item.id}`,
                  controlsWords(typeof title === 'string' ? spokenTitle(title) : '', fields, values)
                )
            : undefined
        }
      />
    );
  }

  function render(id: string): ReactNode {
    const item = nodes?.get(id);
    if (!item) return unavailable;
    if (asks?.at === id)
      return (
        <AskBlock
          key="ask"
          ask={asks.ask}
          {...answers}
          send={(words, answer) => answers.send(words, answer, asks.ask)}
          changed={enter}
          confirmSuggestions={asks.confirmSuggestions}
        />
      );
    if (asks?.hidden.has(id)) return null;
    const key = item.id + ':' + item.component;
    const draft = forComponent(id);
    switch (item.component) {
      case 'Row':
      case 'Column':
        return (
          <Box key={key} item={item}>
            {(item.children as string[]).map(render)}
          </Box>
        );
      case 'Card':
        return (
          <Box key={key} item={item}>
            {render(item.child as string)}
          </Box>
        );
      case 'Divider':
        return <Rule key={key} item={item} />;
      case 'Text':
        return <Words key={key} item={item} />;
      case 'Notice':
        return <Remark key={key} item={item} />;
      case 'Button': {
        const child = nodes?.get(item.child as string);
        return child?.component === 'Text' ? (
          <DraftButton key={key} item={item} child={child} draft={draft} fields={fieldValues} />
        ) : (
          unavailable
        );
      }
      case 'Controls':
        return controls(item);
      default:
        return (
          <ScientificView
            key={key}
            item={drawn.nodes?.get(id) ?? item}
            moves={controlsOf(surface, id).length > 0}
            draft={draft}
            review={
              editable &&
              onPrompt &&
              question?.event.action.sourceComponentId === id && (
                <InlineQuestion
                  question={question}
                  onPrompt={onPrompt}
                  close={() => setQuestion(null)}
                />
              )
            }
            figure={id === 'root' && item.component === 'Figure' ? figure : undefined}
            onAsk={
              editable && onPrompt
                ? (asked) =>
                    void askAboutFigure(onPrompt, { ...asked, key: `${surface.surfaceId}#${id}` })
                : undefined
            }
            onOpen={
              viewKey && onOpenArtifact
                ? () =>
                    onOpenArtifact({
                      kind: 'view',
                      key: `view:${viewKey}/${surface.surfaceId}#${id}`,
                      title: viewTitle(item),
                      // With the values its controls stand at.
                      surface: edited,
                      componentId: id,
                    })
                : undefined
            }
          />
        );
    }
  }

  return (
    <div className="br-a2ui not-prose" role="group" aria-label="Assistant response">
      {render(only ?? 'root')}
      {only && controlsOf(edited, only).map(render)}
      {issue && (
        <Note tone="warning" role="alert">
          {issue}
        </Note>
      )}
    </div>
  );
}
