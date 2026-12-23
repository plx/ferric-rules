(deftemplate m (multislot vs) (slot k))
(defrule tm (m (vs $?pre 1|99 x) (k z)) => (printout t "tm" crlf))
(defrule fa (forall (item ?n x) (item ?n&~0|1|2 x)) => (printout t "forall" crlf))
(deffacts f (m (vs 1 x) (k z)) (item 5 x))
