import { load } from 'js-yaml';
import isEqual from 'lodash/isEqual';
import type { Workflow } from '../../api';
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
  credit: 'BaranziniLab',
  facts: [
    ['Format', 'YAML'],
    ['Version', template.version],
  ],
  summary: 'Adding saves a copy. ' + copy.reviewData,
  details: template.instructions,
};

// Manifests store no origin. Only the unchanged definition identifies a copy.
// The manifest's path, slash command and schedule belong to its owner.
export function matchesWorkflowListing(workflow: Workflow): boolean {
  return isEqual(workflow, template);
}
