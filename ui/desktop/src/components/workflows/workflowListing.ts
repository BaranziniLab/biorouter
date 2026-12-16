import { load } from 'js-yaml';
import isEqual from 'lodash/isEqual';
import omit from 'lodash/omit';
import type { Workflow } from '../../api';
import credits from '../baam/credits.fallback.json';
import type { LibraryItem } from '../library/types';
import { workflowsCopy as copy } from './copy';

// The site publishes this file outside registry.json. Keep a reviewed, offline copy so
// adding it never executes a remote edit. workflowListing.test.ts checks byte parity.
export const workflowYaml = `version: 1.0.0
title: EHR Diabetes Demographics and Reporting Dashboard
description: A workflow for querying an OMOP-based EHR to derive a disease cohort (e.g., T2D), summarize demographics, and produce sharable visual outputs.
instructions: Use an OMOP CDM clinical database to identify a patient cohort via diagnosis concepts (e.g., matching condition_occurrence to relevant concepts in concept). Then, join to person to obtain demographics (gender, age via year_of_birth, race, ethnicity) and compute counts and percentages. Present results as both a concise HTML report and, optionally, an interactive R Shiny dashboard with charts and tables. When tooling is available, run SELECT-only queries through a clinical data extension (e.g., medcp.query_clinical_records), and use Developer file tools (e.g., developer.text_editor) to generate files on disk (HTML and an R Shiny app folder). Make output locations explicit (e.g., /Users/<user>/Desktop) and ensure visualizations include clear labels and percentages.
extensions: []
activities:
  - Count disease cohort
  - Demographic breakdowns
  - Generate HTML report
  - Build Shiny dashboard
  - Age distribution analysis
parameters: []
icon: |
  <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#3a62a3" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
    <path d="M8 14.25a4.5 4.5 0 0 0 4.5-4.5c0-1.3-.65-2.5-1.95-3.55S8.35 3.6 8 2c-.35 1.6-1.25 3.15-2.55 4.2C4.15 7.25 3.5 8.45 3.5 9.75A4.5 4.5 0 0 0 8 14.25Z"/>
    <path d="M5.5 11.25 7 9.75l1.5 1 2-2"/>
  </svg>
`;

const template = load(workflowYaml) as Workflow;

export const workflowListing: LibraryItem = {
  id: 'market:ehr-diabetes-dashboard',
  registryId: 'ehr-diabetes-dashboard',
  source: 'market',
  name: 'EHR Diabetes Demographics & Reporting Dashboard',
  description:
    'Finds a type 2 diabetes cohort in an OMOP clinical database, summarizes its demographics (gender, age, race and ethnicity), and writes an HTML report and an R Shiny dashboard. It runs at any site with an OMOP database, and the patient records stay there.',
  category: 'Clinical',
  tags: ['Federated', 'OMOP CDM', 'EHR', 'R Shiny', 'Demographics'],
  keywords: ['cohort', 'html', 'report'],
  download: {
    filename: 'ehr-diabetes-dashboard.yaml',
    url: 'https://biorouter.ucsf.edu/assets/ehr-diabetes-recipe.yaml',
  },
  // The page names the publisher on the listing and the curator under the Workflows shelf.
  credit: { line: 'BaranziniLab', curator: credits.curated_by },
  release: template.version ? [template.version] : undefined,
  facts: [['Format', 'YAML']],
  about: ['Adding saves a copy. ' + copy.reviewData],
  sections: [{ title: 'Instructions', text: template.instructions ?? undefined }],
};

// Manifests store no origin. Only the unchanged definition identifies a copy.
// The manifest's path, slash command and schedule belong to its owner.
// The icon is left out on both sides: a copy saved before the listing had one, or by a
// client that drops the `icon:` key, is still the same definition.
export function matchesWorkflowListing(workflow: Workflow): boolean {
  return isEqual(omit(workflow, 'icon'), omit(template, 'icon'));
}
