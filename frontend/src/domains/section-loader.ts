import { createContext } from "svelte";

type Schedule = <T>(load: () => Promise<T>) => Promise<T>;
export const [getSectionLoader, setSectionLoader] = createContext<Schedule>();

export function createSectionLoader(): Schedule {
  let tail = Promise.resolve();
  return load => {
    const result = tail.then(load);
    tail = result.then(() => {}, () => {});
    return result;
  };
}
