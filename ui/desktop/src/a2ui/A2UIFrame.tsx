import { useId, useRef, type CSSProperties, type ReactNode, type Ref } from 'react';
import { useWidth } from '../components/artifacts/ArtifactActions';
import { useFigure } from './science/figureStyle';
import '../components/artifacts/inline-artifact.css';
import './a2ui.css';

interface FrameProps {
  title: string;
  /** The page prints its own title: ours is there for a screen reader alone. */
  titleHidden?: boolean;
  /** What a look asks of the title. */
  titleStyle?: CSSProperties;
  caption?: string;
  children: ReactNode;
  compact?: boolean;
  /** The row of actions on the title's line. */
  actions?: ReactNode;
  /** The box Copy takes a picture of. */
  bodyRef?: Ref<HTMLDivElement>;
}

/** The one block of a view in an answer: a title, the view, a caption. No card and no edge. */
export function A2UIFrame({
  title,
  titleHidden = false,
  titleStyle,
  caption,
  children,
  compact = false,
  actions,
  bodyRef,
}: FrameProps) {
  const titleId = useId();
  const captionId = useId();
  const block = useRef<HTMLElement>(null);
  const width = useWidth(block);
  const { core, scale } = useFigure();
  if (compact) {
    return (
      <div className="br-a2ui-compact" role="group" aria-label={title}>
        {children}
      </div>
    );
  }
  // The style's own title at this width, as an HTML figure prints it.
  const size = { '--title-size': `${core.titleSize(width || 720) * scale}px` } as CSSProperties;
  return (
    <figure
      ref={block}
      className="br-figure-block"
      data-figure-block=""
      data-own-title={titleHidden ? '' : undefined}
      style={size}
      aria-labelledby={titleId}
      aria-describedby={caption ? captionId : undefined}
    >
      <h3
        id={titleId}
        className={titleHidden ? 'sr-only' : 'br-figure-title'}
        style={titleHidden ? undefined : titleStyle}
      >
        <bdi>{title}</bdi>
      </h3>
      {actions}
      <div ref={bodyRef} className="br-figure-body">
        {children}
      </div>
      {caption && (
        <figcaption className="br-figure-caption">
          <span id={captionId} dir="auto">
            {caption}
          </span>
        </figcaption>
      )}
    </figure>
  );
}
