; Reset asserts each module's deffacts with that module current. An auto-focus
; push in between changes it for the rest of the module's deffacts, and reset
; ends in MAIN.
(defmodule MAIN (export deftemplate ?ALL))
(deftemplate go)
(defglobal ?*g* = main)
(defmodule B (import MAIN deftemplate ?ALL))
(defglobal ?*g* = b)
(defrule pushed (declare (auto-focus TRUE)) (go) =>
  (printout t "focus " (get-focus-stack) crlf)
  (facts *))
(deffacts b1 (in-b ?*g*) (b-rules (get-defrule-list)))
(defrule MAIN::done => (printout t "done " (get-defrule-list) crlf))
(deffacts MAIN::m1 (before ?*g*) (go) (after ?*g* (get-defrule-list)))
(deffacts MAIN::m2 (next ?*g*))
