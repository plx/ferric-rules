(defmodule A (export deftemplate shown))
(deftemplate A::shown (slot v))
(deftemplate A::hidden (slot v))
(defmodule C (import A deftemplate shown hidden))
