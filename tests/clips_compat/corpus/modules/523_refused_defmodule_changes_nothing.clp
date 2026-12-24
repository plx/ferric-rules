; A refused defmodule keeps the lists of the module and the current module.
(defmodule A (export ?ALL))
(deftemplate A::p (slot x))
(defmodule B)
(defrule MAIN::go =>
  (set-current-module B)
  (printout t (build "(defmodule A)") " " (get-current-module) crlf)
  (build "(defmodule C (import A ?ALL))")
  (printout t (build "(deffacts C::d (p (x 1)))") " " (get-current-module) crlf)
  (set-current-module B)
  (build "(defrule in-b =>)")
  (printout t (get-defrule-list *) crlf))
