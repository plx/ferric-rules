; The initializer reads globals in the current module, which does not see step.
(defmodule LIB (export ?ALL))
(defglobal LIB ?*step* = 1 ?*level* = (create$ ?*step*))
(defmodule APP (import LIB defglobal level))
(defrule APP::r (declare (auto-focus TRUE)) =>
  (printout t (bind ?*level* 9) crlf)
  (printout t (bind ?*level*) crlf)
  (printout t "never" crlf))
