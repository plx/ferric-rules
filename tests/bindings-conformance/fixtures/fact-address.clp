(deftemplate holder (slot at) (slot unset (type FACT-ADDRESS)))
(defglobal ?*address* = FALSE)
(deffacts seed (item))
(defrule capture ?f <- (item) =>
  (bind ?*address* ?f)
  (assert (holder (at ?f))))
