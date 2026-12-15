import { Component as ReactComponent, useContext, useId, useState, type ReactNode } from 'react';
import type { ArtifactSource } from '../components/artifacts/artifactTypes';
import { FilePen } from '../components/icons/app-icons';
import { Button } from '../components/ui/button';
import { Note } from '../components/ui/note';
import { askAboutFigure, followUpText } from './composerDraft';
import { FigurePlaceContext } from './figurePlace';
import { InlineQuestion, type Question } from './InlineQuestion';
import { record } from './data';
import { resolveComponents, setModelValue } from './engine';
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
import {
  displayField,
  DraftButton,
  ReplyChoices,
  SurfaceField,
  type Draft,
  type FieldValue,
} from './SurfaceControls';
import './a2ui.css';

export interface SurfaceViewProps {
  surface: Surface;
  onPrompt?: Prompt;
  readOnly?: boolean;
  /** Keep local chart exploration across this block's closing delimiter. */
  awaitingClose?: boolean;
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
  const live = props.awaitingClose || (!props.readOnly && !!props.onPrompt);
  return (
    <SurfaceBoundary key={source.revision + ':' + (live ? 'live' : 'read')}>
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
  readOnly = false,
  figure,
  only,
  viewKey,
  onOpenArtifact,
}: SurfaceViewProps) {
  const guideId = useId();
  const [view, setView] = useState(() => originalView(surface));
  const [issue, setIssue] = useState('');
  const [question, setQuestion] = useState<Question | null>(null);
  const { nodes, edited } = view;
  if (!nodes) return unavailable;
  const visible = [...nodes.values()].filter((item) => !only || item.id === only);
  const fields = visible.filter((item) => fieldTypes.has(item.component));
  const fieldValues = fields.map(displayField);
  const hasInput = fields.length > 0 || visible.some((item) => item.component === 'ParameterForm');
  const editable = !readOnly && !!onPrompt;

  // An edit belongs only to this mounted answer. Bindings share the local model,
  // but editing a literal must never overwrite a same-named key in that model.
  function update(id: string, value: FieldValue) {
    if (!editable) return;
    const original = edited.components.get(id);
    if (!original) return;
    try {
      const path = record(original.value) ? original.value['@path'] : undefined;
      const next =
        typeof path === 'string'
          ? { ...edited, dataModel: setModelValue(edited.dataModel, path, value) }
          : { ...edited, components: new Map(edited.components).set(id, { ...original, value }) };
      setView({ edited: next, nodes: resolveComponents(next) });
      setIssue('');
    } catch {
      setIssue('That value could not be used here. The previous value is still in place.');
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

  function render(id: string): ReactNode {
    const item = nodes?.get(id);
    if (!item) return unavailable;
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
      case 'TextField':
      case 'CheckBox':
      case 'ChoicePicker':
        return (
          <SurfaceField
            key={key}
            item={item}
            guideId={guideId}
            readOnly={!editable}
            update={(value) => update(id, value)}
          />
        );
      case 'Decision':
        return <ReplyChoices key={key} item={item} draft={draft} />;
      default:
        return (
          <ScientificView
            key={key}
            item={item}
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
                      surface,
                      componentId: id,
                    })
                : undefined
            }
          />
        );
    }
  }

  const draftFields =
    fields.length && !visible.some((item) => item.component === 'Button')
      ? forComponent(fields[0].id)
      : undefined;
  return (
    <div className="br-a2ui not-prose" role="group" aria-label="Assistant response">
      {editable && hasInput && (
        <p id={guideId} className="br-a2ui-guide">
          Never enter passwords, API keys, or other secrets.
        </p>
      )}
      {render(only ?? 'root')}
      {draftFields && (
        <Button
          type="button"
          size="sm"
          variant="secondary"
          onClick={() =>
            draftFields('Here are my responses.', 'reply', {
              fields: fieldValues,
            })
          }
        >
          <FilePen aria-hidden />
          Draft field values
        </Button>
      )}
      {issue && (
        <Note tone="warning" role="alert">
          {issue}
        </Note>
      )}
    </div>
  );
}
