import React, { useState, useCallback, useId, useMemo } from 'react';
import { useRuntimeFields, type RuntimeField } from '../../a2ui/RuntimePrompt';
import { Input } from './input';
import { Checkbox } from './Checkbox';
import { Button } from './button';
import { cn } from '../../utils';

interface JsonSchemaProperty {
  type?: string;
  /** The field's name for a person ("Cohort"). The key ("cohort", "sample_id") is the fallback. */
  title?: string;
  description?: string;
  default?: unknown;
  enum?: string[];
  /** Display names parallel to `enum` (legacy MCP elicitation shape). */
  enumNames?: string[];
  /** `{ const, title }` choices (current MCP elicitation shape). */
  oneOf?: Array<{ const: string; title?: string }>;
  minimum?: number;
  maximum?: number;
  minLength?: number;
  maxLength?: number;
}

export interface JsonSchema {
  type?: string;
  properties?: Record<string, JsonSchemaProperty>;
  required?: string[];
  title?: string;
  description?: string;
}

interface JsonSchemaFormProps {
  schema: JsonSchema;
  onSubmit: (data: Record<string, unknown>) => void;
  onCancel?: () => void;
  submitLabel?: string;
  cancelLabel?: string;
  disabled?: boolean;
}

export default function JsonSchemaForm({
  schema,
  onSubmit,
  onCancel,
  submitLabel = 'Submit',
  cancelLabel = 'Cancel',
  disabled = false,
}: JsonSchemaFormProps) {
  // Use positional component ids; a schema property is a data key, never a component
  // reference or a JSON Pointer. The original schema remains authoritative for validation.
  const fields = useMemo(
    () =>
      Object.entries(schema.properties ?? {}).map(([key, prop], index): RuntimeField => {
        const id = 'field-' + index;
        const label = prop.title || (prop.type === 'boolean' && prop.description) || key;
        const options = prop.oneOf?.length
          ? prop.oneOf.map((o) => ({ value: o.const, label: o.title || o.const }))
          : prop.enum?.map((o, i) => ({ value: o, label: prop.enumNames?.[i] || o }));
        if (options) return { id, component: 'ChoicePicker', label, options };
        return { id, component: prop.type === 'boolean' ? 'CheckBox' : 'TextField', label };
      }),
    [schema.properties]
  );
  useRuntimeFields(fields);
  const [formData, setFormData] = useState<Record<string, unknown>>(() => {
    const initial: Record<string, unknown> = {};
    if (schema.properties) {
      for (const [key, prop] of Object.entries(schema.properties)) {
        if (prop.default !== undefined) {
          initial[key] = prop.default;
        } else if (prop.type === 'boolean') {
          initial[key] = false;
        } else if (prop.type === 'number' || prop.type === 'integer') {
          initial[key] = prop.minimum ?? 0;
        } else {
          initial[key] = '';
        }
      }
    }
    return initial;
  });

  const [errors, setErrors] = useState<Record<string, string>>({});

  // Every field's id is the form's own prefix plus its key, never the bare key: two elicitation
  // cards in one chat that both ask for `cohort` would otherwise put two `id="cohort"` on the
  // page, and the second card's label would name the first card's field (WS-TOOLS-2).
  const idPrefix = useId();
  const fieldId = (key: string) => `${idPrefix}field-${key}`;

  const validateField = useCallback(
    (key: string, value: unknown): string | null => {
      const prop = schema.properties?.[key];
      if (!prop) return null;

      const isRequired = schema.required?.includes(key);

      if (isRequired && (value === '' || value === null || value === undefined)) {
        return 'This field is required';
      }

      if (prop.type === 'string' && typeof value === 'string') {
        if (!isRequired && value === '') return null;

        if (prop.minLength !== undefined && value.length < prop.minLength) {
          return `Minimum length is ${prop.minLength}`;
        }
        if (prop.maxLength !== undefined && value.length > prop.maxLength) {
          return `Maximum length is ${prop.maxLength}`;
        }
      }

      if ((prop.type === 'number' || prop.type === 'integer') && typeof value === 'number') {
        if (prop.minimum !== undefined && value < prop.minimum) {
          return `Minimum value is ${prop.minimum}`;
        }
        if (prop.maximum !== undefined && value > prop.maximum) {
          return `Maximum value is ${prop.maximum}`;
        }
      }

      return null;
    },
    [schema]
  );

  const handleChange = useCallback(
    (key: string, value: unknown) => {
      setFormData((prev) => ({ ...prev, [key]: value }));

      const error = validateField(key, value);
      setErrors((prev) => {
        if (error) {
          return { ...prev, [key]: error };
        }
        const newErrors = { ...prev };
        delete newErrors[key];
        return newErrors;
      });
    },
    [validateField]
  );

  const handleSubmit = useCallback(
    (e: React.FormEvent) => {
      e.preventDefault();

      const newErrors: Record<string, string> = {};
      if (schema.properties) {
        for (const key of Object.keys(schema.properties)) {
          const error = validateField(key, formData[key]);
          if (error) {
            newErrors[key] = error;
          }
        }
      }

      if (Object.keys(newErrors).length > 0) {
        setErrors(newErrors);
        return;
      }

      onSubmit(formData);
    },
    [formData, onSubmit, schema.properties, validateField]
  );

  const renderField = (key: string, prop: JsonSchemaProperty, field: RuntimeField) => {
    const value = formData[key];
    const error = errors[key];
    const isRequired = schema.required?.includes(key);

    if (field.component === 'ChoicePicker') {
      return (
        <select
          id={fieldId(key)}
          value={String(value ?? '')}
          onChange={(e) => handleChange(key, e.target.value)}
          disabled={disabled}
          // The native <select> is a text field wearing a different tag, so it
          // takes the <Input> chrome exactly (§3.2): the 32px md rung, an 8px
          // inset and the filled field (`.br-field`, R-27): the rest fill, the
          // hover step, and the focus and invalid edges.
          className={cn(
            'br-field flex h-8 w-full rounded-element border px-2 text-label transition-[color,background-color,border-color] disabled:cursor-not-allowed disabled:opacity-50',
            error && 'border-border-danger'
          )}
        >
          {!isRequired && <option value="">Select…</option>}
          {field.options.map((option) => (
            <option key={option.value} value={option.value}>
              {option.label}
            </option>
          ))}
        </select>
      );
    }

    if (field.component === 'CheckBox') {
      return (
        <label className="flex items-center gap-2 cursor-pointer">
          {/* The shared Checkbox (spec 2.6): a 16px box in a 24px target, 8px from its label. */}
          <Checkbox
            id={fieldId(key)}
            checked={Boolean(value)}
            onChange={(e) => handleChange(key, e.target.checked)}
            disabled={disabled}
          />
          <span className="text-label text-text-default">{field.label}</span>
        </label>
      );
    }

    if (prop.type === 'number' || prop.type === 'integer') {
      return (
        <Input
          type="number"
          id={fieldId(key)}
          value={String(value ?? '')}
          onChange={(e) => {
            const numValue =
              prop.type === 'integer' ? parseInt(e.target.value, 10) : parseFloat(e.target.value);
            handleChange(key, isNaN(numValue) ? '' : numValue);
          }}
          min={prop.minimum}
          max={prop.maximum}
          step={prop.type === 'integer' ? 1 : 'any'}
          disabled={disabled}
          className={error ? 'border-border-danger' : ''}
        />
      );
    }

    return (
      <Input
        type="text"
        id={fieldId(key)}
        value={String(value ?? '')}
        onChange={(e) => handleChange(key, e.target.value)}
        minLength={prop.minLength}
        maxLength={prop.maxLength}
        disabled={disabled}
        className={error ? 'border-border-danger' : ''}
      />
    );
  };

  if (!schema.properties || Object.keys(schema.properties).length === 0) {
    return <div className="text-text-muted text-body">No fields to display</div>;
  }

  return (
    <form onSubmit={handleSubmit} className="flex flex-col gap-4">
      {Object.entries(schema.properties).map(([key, prop], index) => {
        const field = fields[index];
        const isRequired = schema.required?.includes(key);
        const error = errors[key];

        if (field.component === 'CheckBox') {
          return (
            <div key={key} data-a2ui-component={field.component} className="flex flex-col gap-1">
              {renderField(key, prop, field)}
              {/* A titled checkbox reads its title, so its description is the line under it, as
                  every other field's is. An untitled one reads the description as its label. */}
              {prop.title && prop.description && (
                <span className="text-supporting text-text-muted">{prop.description}</span>
              )}
              {error && <span className="text-text-danger text-supporting">{error}</span>}
            </div>
          );
        }

        return (
          <div key={key} data-a2ui-component={field.component} className="flex flex-col gap-1">
            {/* The schema's `title` is the name a person reads; the key is a machine name
                (principle 10), shown only when the schema gives no title. */}
            <label htmlFor={fieldId(key)} className="text-label text-text-default">
              {field.label}
              {isRequired && <span className="text-text-danger ml-1">*</span>}
            </label>
            {prop.description && prop.type !== 'boolean' && (
              <span className="text-supporting text-text-muted">{prop.description}</span>
            )}
            {renderField(key, prop, field)}
            {error && <span className="text-text-danger text-supporting">{error}</span>}
          </div>
        );
      })}

      <div className="flex justify-end gap-2">
        {onCancel && (
          <Button
            data-a2ui-component="Button"
            type="button"
            variant="ghost"
            size="sm"
            onClick={onCancel}
            disabled={disabled}
          >
            {cancelLabel}
          </Button>
        )}
        <Button data-a2ui-component="Button" type="submit" size="sm" disabled={disabled}>
          {submitLabel}
        </Button>
      </div>
    </form>
  );
}
