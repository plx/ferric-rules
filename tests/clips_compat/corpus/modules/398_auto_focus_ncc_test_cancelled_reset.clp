(defmodule MAIN (export ?ALL))
(deftemplate MAIN::a)
(deftemplate MAIN::b)
(deftemplate MAIN::p)
(defmodule WATCH (import MAIN ?ALL))
(defrule WATCH::af (declare (auto-focus TRUE)) (p) (not (and (a) (b))) (a) (test (eq 1 1)) => (printout t af crlf))
(defrule WATCH::plain (p) => (printout t plain crlf))
; The facts come last because installing these rules after them does not yet
; replay the assertion order that makes the transient push (#480).
(deffacts MAIN::init (b) (p) (a))
