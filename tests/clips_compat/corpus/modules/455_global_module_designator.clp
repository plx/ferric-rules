;; The module that a defglobal names owns the global and becomes current, so the
;; deffunction after it is visible to the template default.
;; Level: interaction
;; Covers: modules, defmodule, defglobal, deftemplate, default-dynamic, deffunction, source-order
(defmodule MAIN (export ?ALL))
(defmodule ASK (import MAIN ?ALL))
(defglobal MAIN ?*rule-index* = 1)
(deffunction generate-rule-name () (bind ?name (sym-cat rule- ?*rule-index*)) (bind ?*rule-index* (+ ?*rule-index* 1)) ?name)
(deftemplate MAIN::rule (slot name (default-dynamic (generate-rule-name))))
(deffacts MAIN::kb (rule) (rule))
(defrule MAIN::show (rule (name ?n)) => (printout t ?n crlf))
