;; A rule written after a qualified deffunction belongs to its module and sees it.
;; Level: boundary
;; Covers: modules, defmodule, deffunction, qualified-names, module-visibility
(defmodule A (export ?ALL))
(defmodule B (export ?ALL))
(defrule MAIN::report (declare (salience -10))
  => (printout t (get-defrule-list A) (get-defrule-list B) crlf))
(deffunction A::value () 1)
(defrule unqualified (declare (auto-focus TRUE)) => (printout t "value " (value) crlf))
