import {createContext} from "svelte";

export const [getPageTitle, setPageTitle] = createContext<{
  placement: () => "header" | "section" | "page";
  show: (title: string) => void;
}>();
