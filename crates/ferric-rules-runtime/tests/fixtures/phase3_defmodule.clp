;; Phase 3 fixture: defmodule
;; Demonstrates module declaration, focus-based execution, and rule isolation.

(defmodule MAIN (export ?ALL))

(defrule start
   (begin)
   =>
   (focus COUNTER)
   (assert (started)))

(defmodule COUNTER (import MAIN ?ALL))

(defrule count-step
   (count-trigger)
   =>
   (assert (counted)))

(deffacts startup
   (begin)
   (count-trigger))
