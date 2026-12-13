import {
  saveWorkflow as saveWorkflowApi,
  listWorkflows,
  parseWorkflow,
  WorkflowManifest,
} from '../api';
import type { Workflow } from './index';
import { errorMessage } from '../utils/conversionUtils';

function workflowRequestError(error: unknown): Error {
  if (error instanceof Error) return error;
  return new Error(typeof error === 'string' ? error : errorMessage(error, 'Unknown error'));
}

export const saveWorkflow = async (
  workflow: Workflow,
  workflowId?: string | null
): Promise<string> => {
  try {
    const response = await saveWorkflowApi({
      body: {
        workflow,
        id: workflowId,
      },
      throwOnError: true,
    });
    return response.data.id;
  } catch (error) {
    throw workflowRequestError(error);
  }
};

export const listSavedWorkflows = async (): Promise<WorkflowManifest[]> => {
  const { data } = await listWorkflows({ throwOnError: true });
  return data.manifests;
};

export async function parseWorkflowFromFile(fileContent: string): Promise<Workflow> {
  try {
    const response = await parseWorkflow({
      body: { content: fileContent },
      throwOnError: true,
    });
    return response.data.workflow;
  } catch (error) {
    throw workflowRequestError(error);
  }
}

const parseLastModified = (val: string | Date): Date => {
  return val instanceof Date ? val : new Date(val);
};

export const convertToLocaleDateString = (lastModified: string): string => {
  if (lastModified) {
    return parseLastModified(lastModified).toLocaleDateString();
  }
  return '';
};

export const getStorageDirectory = (isGlobal: boolean): string => {
  if (isGlobal) {
    return '~/.config/biorouter/workflows';
  } else {
    // For directory workflows, build absolute path using working directory
    const workingDir = window.appConfig.get('BIOROUTER_WORKING_DIR') as string;
    return `${workingDir}/.biorouter/workflows`;
  }
};
