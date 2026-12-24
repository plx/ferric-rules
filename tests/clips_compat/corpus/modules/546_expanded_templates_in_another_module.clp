; A query looks up the names that $?*names* supplies in the current module, and a name
; in its source in the module of the rule.
(defmodule MAIN (export ?ALL))
(deftemplate MAIN::item (slot v))
(defglobal MAIN ?*names* = (create$ item))
(deffacts MAIN::start (item (v main)))
(defmodule OTHER)
(deftemplate OTHER::item (slot v))
(deffacts OTHER::start (item (v other)))
(defmodule EMPTY)
(defrule MAIN::queries
   =>
   (do-for-all-facts ((?i $?*names*)) TRUE (printout t ?i:v crlf))
   (set-current-module OTHER)
   (do-for-all-facts ((?i $?*names*)) TRUE (printout t ?i:v crlf))
   (do-for-all-facts ((?i item)) TRUE (printout t ?i:v crlf))
   (do-for-all-facts ((?i (create$ item))) TRUE (printout t ?i:v crlf))
   (do-for-all-facts ((?i item $?*names*)) TRUE (printout t ?i:v " "))
   (printout t (length$ (find-all-facts ((?i $?*names*)) (eq ?i:v other))) crlf)
   (set-current-module EMPTY)
   (do-for-all-facts ((?i $?*names*)) TRUE (printout t never crlf))
   (printout t never crlf))
