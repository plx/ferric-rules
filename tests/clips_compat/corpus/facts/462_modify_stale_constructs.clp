; A later part of the same construct or reset can copy a fact that is gone.
(deftemplate item (slot n))
(defglobal
  ?*a* = (assert (item (n 1)))
  ?*b* = (modify ?*a* (n 2))
  ?*c* = (duplicate ?*a* (n 3)))
(deftemplate pair
  (slot gone (default (progn (retract ?*b*) yes)))
  (slot copy (default (duplicate ?*b* (n 4)))))
(defglobal ?*last* = none)
(defglobal ?*last* = (if (symbolp ?*last*)
  then (assert (item (n 5))) else (duplicate ?*last* (n 6))))
(deffacts seed (copied (duplicate ?*a* (n 7))))
(defrule show
  (copied ?f)
  =>
  (printout t ?*a* " " ?*b* " " ?*c* " " ?*last* " " ?f crlf)
  (do-for-all-facts ((?i item)) TRUE (printout t (fact-index ?i) ": " ?i:n crlf))
  (bind ?p (assert (pair)))
  (printout t (fact-slot-value ?p gone) " " (fact-slot-value ?p copy) crlf))
