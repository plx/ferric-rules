;; Five nested `not` groups, none of which cancels.
(deffacts d (a) (b) (c) (d))
(defrule r (not (and (a) (not (and (b) (not (and (c) (not (and (d) (not (e))))))))))
  => (printout t "five nested groups" crlf))
